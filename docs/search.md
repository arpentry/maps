# Searching by name

A proposal for typeahead over the map's own data. How should the map answer *where is this?*
while the reader is still typing?

The proposal is built: `arpentry-gazetteer` makes the entries, `arpentry-search` the archive
and its reader, and `apps/places` answers from it. What follows keeps the proposal's order and
its reasons, and says where what was built differs.

The corpus is OpenStreetMap, through the collections the pipeline already builds. The archive is
designed for the planet, and was built for Switzerland first and for the planet since (§7). Overture
Maps is a second source behind the same seam, for the map drawn from it (§9), which is the one
`arpentry.com` is deployed with, as `planet-overture.gazetteer`. Every number below is measured: OSM
figures from the Swiss collections in `data/` on 2026-09-16, Overture figures from release
`2026-08-19.0` queried with DuckDB the same day.

## 1. The problem

Typeahead runs on every keystroke, so the budget is 100 ms at the reader, network included.
Retrieval is the easy half. The work is deciding *which* Springfield goes first, and
collapsing the duplicates. On the Swiss extract, `hauptstrasse` names 5,436 highway segments,
`dorfstrasse` 3,679 and `bahnhofstrasse` 3,178. An index that answers with 5,436 results has
not done the job.

One constraint decides the shape before anything else. `docs/serving.md` §4 settles the
serving story: an immutable archive on R2, a Worker over it, the generation in every URL,
nothing to purge. An index that needs a process to stay up, a search cluster or a database,
costs a second deployment and a second failure mode, and gives up what the tile side just
gained. So the index has to be an archive, read the way the tiles are.

## 2. The corpus

Measured on the Swiss collections (347 MB PBF, bbox 5.9,45.8,10.5,47.9) by streaming
`arpentry cat` through a normalizer: NFKD, combining marks dropped, lowercased, punctuation
to space, runs of space collapsed.

| Collection | Features | With a `name` | Distinct names |
| --- | --- | --- | --- |
| `osm.points` | 3,090,425 | 331,393 | 205,929 |
| `osm.lines` | 2,579,019 | 581,413 | 121,677 |
| `osm.areas` | 3,670,696 | 101,344 | 80,592 |
| **Total** | **9,340,140** | **1,014,150** | **374,491** (union) |

Those names hold 209,752 distinct tokens.

**A tenth of the features have a name**, so the gazetteer is an order of magnitude smaller
than the map. It needs a name, a point, a kind and a rank, not geometry, and of the tags
only what a reader reads once they have chosen an answer (§4).

**Streets repeat.** 518,890 named highway segments carry only 109,017 distinct names, 4.8
segments each, because OSM stores a street as the segments its topology gives it. An entry is
therefore one *thing with a name in a place*, not one feature. Merging by name, kind and the
z11 tile of the feature, a stand-in for the locality join of §5, gives **555,286 entries**
from 1,014,150 named features, a ratio of 1.83. By kind: 558,303 streets, 219,633 points of
interest, 80,444 other, 77,298 places, 75,437 natural features, 3,035 administrative.

**One source covers every kind.** Streets, peaks, lakes, boundaries and businesses all arrive
together, everywhere OSM is mapped, with no per-country coverage cliff. §8 records what a
second source would add and what it would cost.

**The planet, two ways.** `planet.osm.pbf` was 88 GB on 2026-09-01, about 250 times the Swiss
extract, which scales §2 to 258 M named features. The OSM wiki counts about 115 M objects
with a name, less than half that. Switzerland is among the most densely mapped countries, so
a ratio taken from its PBF size over-counts elsewhere, and the count beats the guess:

| | Named objects | Entries at the 1.83 merge | Distinct names |
| --- | --- | --- | --- |
| From the wiki's count | 115 M | 63 M | 35 M to 42 M |
| From the Swiss PBF ratio | 258 M | 141 M | 60 M to 95 M |

Call it 35 M to 95 M distinct names. §3 holds at both ends, which is why the width of the
range does not block the design.

## 3. Why the index must shard

The index is a finite-state transducer over normalized names (the `fst` crate): near minimal
space for a set of short strings, prefix queries by walking the automaton, typo tolerance by
intersecting with a Levenshtein automaton, built once and never mutated.

| Set | Keys | FST | Bytes per key |
| --- | --- | --- | --- |
| Full names | 374,491 | 4.2 MB | 11.1 |
| Tokens | 209,752 | 1.4 MB | 6.7 |

Prefix queries cost 6 µs to 122 µs for up to 1,000 hits. A Levenshtein automaton at distance
1 costs about 200 µs all in. Distance 2 costs a few milliseconds, most of it spent building
the automaton rather than searching, so distance 2 belongs in a second pass, tried only when
distance 1 finds too little. Distance 1 alone is built, and is itself tried only when the exact
passes find little (`crates/arpentry-search/src/shard.rs`).

Cost per key stays flat as keys are added:

| Keys | FST | Bytes per key |
| --- | --- | --- |
| 25,000 | 0.3 MB | 11.6 |
| 100,000 | 1.1 MB | 11.3 |
| 374,491 | 4.2 MB | 11.1 |

Flat across a fifteen-fold range, so the planet index grows linearly: 35 M distinct names is
385 MB and 95 M is 1.05 GB. A Worker isolate has 128 MB, wasm allocations included, so the
planet index exceeds it at both ends of the range. **The index has to be cut into shards
small enough that one query fetches one shard whole.** Sharding is forced, not chosen.

Switzerland alone would fit in memory: 5.6 MB of FSTs and about 25 MB with entries and
postings. The first build takes advantage of that by producing few shards, but the format is
the planet's format from the start, so the planet build changes the data and not the code.

Two things to avoid. Do not reach for a search engine: Quickwit, Photon and Pelias all need a
process that stays up, and the inverted index is not the hard part here. Do not walk the FST
by range request, which costs a round trip per node.

## 4. The archive

**Tiers, because a gazetteer generalizes like a map.** The generalization chains already
decide that Switzerland is labelled at zoom 4, Lausanne at zoom 8 and `Rue de Bourg` at zoom
16. That judgement is also the answer to how prominent a place is, so it decides which shard
holds it.

| Tier | Holds | Where it lives |
| --- | --- | --- |
| 0 | entries labelled at zoom 0 to 3 | the archive |
| 1 | zoom 4 to 7 | the archive |
| 2 | zoom 8 to 11 | the archive |
| 3 | zoom 12 and deeper | the archive |

A prominent name therefore lives in a tier of few, wide shards and a side street in a tier
of many, small ones. That is what makes `Tokyo` findable from Lausanne without reading
Japan's shard, and what makes `rue du village` resolve to the local one. Each tier costs
one range read, and an isolate keeps the shards it has read between requests, up to 32 MB of
them (`KEPT` in `crates/arpentry-search/src/index.rs`).

**A tier decides placement and nothing else.** It decided reading too, at first: a query
read only the tiers its zoom had opened, so a reader at a continent read tiers 0 and 1 and
a reader at a street read all four. That was wrong twice over, and the second is the one
that matters.

It gated a cost the shard cache already pays. The wide tiers are the same few shards for
every reader on Earth and are all but always warm; the deep ones follow an anchor that
hardly moves while somebody types a word. Four reads is therefore two cold ones on the first
keystroke of a session and none on the rest, which is what §7 step 5 measures.

And it gated with a cliff. A reader zoomed to their canton looking for a named restaurant
was told *nothing* -- not ranked low, not read at all -- and one zoom closer was told
everything. The tiers were justified as deciding *which* Springfield goes first; in the
query path they decided *whether there is an answer*, which is a different and much worse
question to answer with a step function. So a query now reads every tier at its anchor and
leaves the order to §6. The preference for prominent names at a wide zoom survives as a
slope: the proximity scale widens with the zoom until prominence dominates.

**Within a tier, shards are an adaptive quadtree, not a fixed zoom.** Entries cluster far too
hard for a fixed grid. Counting Overture's 73,631,092 places into z12 cells gives:

| Occupied cells | Median | Mean | p99 | p99.9 | Worst cell |
| --- | --- | --- | --- | --- | --- |
| 656,565 | 4 | 112 | 2,103 | 10,810 | 154,575 |

The worst cell holds 38,000 times the median. A fixed z12 grid would therefore be wrong in
both directions at once: 656,565 shards averaging four entries each, where per-shard automaton
overhead swamps the content, and one shard seven times over any sane budget.

So the tier's shards are a quadtree descended from the root, splitting a node into its four
children only when it exceeds the budget, and the directory records which nodes exist. Depth
follows density: a tier-3 shard over open country may stop at zoom 5, while central Tokyo
descends to zoom 15 or deeper. That is what a PMTiles leaf directory already does, and
`arpentry-pmtiles` supplies both the directory and the async reader over `AsyncReadAt`.

The budget is one range read, so a shard holds on the order of 10,000 to 50,000 entries. At
roughly 100 M planet entries that is about 5,000 shards, a directory four orders of magnitude
smaller than the one the tile archive already carries over its zoom 14 tiles, and small
enough to hold in memory whole. The build uses 20,000 entries (`crates/arpentry-search/src/builder.rs`),
and the first planet build, from OpenStreetMap, came to 69,287,697 entries in 9,978 shards
(`docs/planet.md`).

Each shard is self-contained, so fetching it fetches everything the query needs:

```text
names      FST: normalized full name -> postings offset
terms      FST: normalized token     -> postings offset
postings   entry indices, descending by prominence
entries    point, kind, prominence, display names, locality, feature id, details
```

Two FSTs, because a reader types both ways: `names` answers `bahnhofstr` for *Bahnhofstrasse*,
`terms` answers `gare` for *Rue de la Gare*. A query splits the input into tokens, looks the
complete ones up in `terms`, runs the final one as a prefix over both, and intersects.

**And the places a second time, cut by name.** A reader who types `dieci lausanne` names
where they mean, and the query knows that place's name but not where it is. A lookup by
position cannot answer that, and the tiers do not either: tier 2 holds 23,287 Swiss entries,
every municipality among them, which is over the budget, so it is cut in space. The shard
holding Vevey is then one a reader at Zürich never reads, and on the planet that is the
rule, not the exception. So every settlement and boundary of a village or larger is written
again, into shards cut in the order of their keys, with a directory of each shard's first
key. That is a thumb index, and one read finds any town from anywhere. On Switzerland it is
about 10,000 entries, one shard, and 2% of the archive (22.7 MB to 23.2 MB). Past
prominence 13 lie the 67,730 hamlets and named spots, nine in ten of the places; nobody far
away names them *as where they mean*, and near the reader they are in the shards already
read.

The landmarks are among them, each as the world knows it. From Lisbon, *Eiffel Tower* did not
find it: the words index below reads the two nearest shards that hold an *eiffel* and a
*tower*, and on the planet of November 2026 the one in Paris was the 34th of 331, the Taj
Mahal's the 906th of 1,191. So what at least twenty wikis write about is written here once
more, with its name in every language Wikidata has and the prominence its fame is worth: 6
from a hundred wikis, 7 from fifty, 8 from twenty. That copy answers only who types a name,
or three quarters of one. The entry in the spatial shards stays as the map has it, so nothing
else changes: ranked with the cities for any word of any name, landmarks took 204 of 4,000
first answers in Switzerland, `migros` and `post` among them; as it is they take 28, for
`cern`, `who`, `eth`, `nestle`, `aare` and `rhone`. The last is wrong: Wikidata's Croatian
name for the Rhône's glacier is the river's. A name mistyped is not forgiven from afar.

On the planet, 15,062 of Wikidata's 33,294 are on the map. Of 47 famous places asked for from
four places far away, the first answer is right 173 times in 188, where it was 46. The price is
the common words that are some landmark's whole name in some language. Of 5,778 searches made
from 54 cities, 646 have another first answer, nearly all for `tower`, `rathaus`, `cathedral`
and a dozen like them, whose first answer was as a rule a far village of that name; 54 lost one
within 50 km of the reader, such as `botanical garden` in Rome, which is now Moscow's, and 12
gained one. In the shards cut by name a landmark has only the names that fall in each, and the
one it is shown by: with all eighty in every shard the largest was 24 MB opened, where it is 11.

An archive with landmarks wants a reader that knows to ask for most of the name, so the Worker
is deployed before it; that reader answers from an archive without them as it always did.

**And every word a third time, with where it occurs.** A reader in Zermatt typing `dieci`
was told that nothing on the map is called that. OpenStreetMap has a `10'dieci` in Sion and
a `Dieci Style Factory` in Lugano, but the shards at Zermatt were the only ones asked. That
is the tier gate's cliff again: it was drawn at a zoom and now at a shard's edge, and it
answers *whether there is an answer* when the question was *which one goes first*. The
spatial shards answer *what is called this near here*. Nothing answered *where is anything
called this*, and a hamlet is not named from far away, but a chain, a brand or a street
name is.

So every word of every name is written once more, cut by key like the places. With each
word go the positions in the directory of the shards it occurs in, not the entries. It
therefore grows with the vocabulary and not with the map: `hauptstrasse` is 5,436 segments
and a handful of shards. A query whose shards at the anchor cannot fill the answer looks its
words up there, every complete word exactly and the last as a prefix, and intersects the
shards that hold them. It then reads the nearest two it has not read already, and ranks
what they hold like anything else, so the far answers come with their distance priced in.
One read of the words index covers the whole map. The words of a query are rarely
neighbours in key order, so each is looked up in the shard its own key falls in, and a
complete word's shard is the one its prefix was found in a keystroke earlier. On
Switzerland it is three shards and 1.4 MB, 6% of the archive (23.2 MB to 24.6 MB). A name
found at the reader never reads it, so a query that was answered before costs what it did.

The three directories lie end to end, so opening the archive is still two reads.

**The postings run in descending prominence.** This one decision bounds the work per query:
the Worker takes the first few hundred, stops, and ranks those properly. Without it,
`hauptstrasse` costs 5,436 scored candidates in Switzerland and far more on the planet. The
pipeline pays at build time so the Worker does not.

**Every name keys the same entry.** `Geneva`, `Genève`, `Genf` and `Ginevra` find one place.
An answer carries the name the map writes and the others it has; `/search` takes no language,
and choosing one of them is not built.

**An entry carries its OSM identifier**, so a search result names a feature the tiles already
draw. The map can select it, outline it, or fly to its bounds without a second lookup. A
gazetteer built from another source would have to match its entries back to the rendered
features first, which is the conflation problem nobody solves cheaply.

**And what a reader reads once they have chosen it**: what it is, its address, when it
opens, its phone and website, whether a wheelchair gets in, a peak's height, and where else
it is described. Carried and never searched, so none of it ranks or keys anything. The
list is an admission, in `arpentry-gazetteer`'s `details`, taken from what named Swiss
points of interest carry most: the operator, the website, the opening hours and the phone
on a third to a fifth of them, and a Wikidata item, a Wikipedia article or a UIC stop code
on one in twenty. Notes such as `description` and `image` are left out, at a hundred bytes
each. Carrying them as raw tags, as version 4 did, grew the Swiss archive by 22% (24.6 MB
to 30.0 MB) and the first keystroke on a viewport from 7.8 ms to 10.2 ms native. Fetching
them on click instead, by feature, would keep the first read as it was, at the cost of a
second request and a second index, and is the move if that 22% ever matters.

**They are stored as what they mean, not as the tags they came as.** An OpenStreetMap
value is text anyone can write, and opening hours are a grammar of their own that mappers
spell a dozen ways. So the builder reads each value once, leniently, and keeps it only if
it reads: a website becomes a link with its scheme, a Wikidata item its number, a
wheelchair's `designated` its `yes`, a phone the numbers it holds. What does not read is
left out rather than handed to a page to second-guess. The Worker renders these typed
details as JSON, and the page shows them without parsing anything.

Opening hours are the one worth the trouble: a reader wants to know whether a place is
open *now*, which a page can only say from something it can evaluate. The builder parses
`opening_hours` with `opening-hours-syntax`, a parser of OpenStreetMap's specification. A
value the grammar refuses first goes through a repair pass for the spellings a reader
would not hesitate over: `Lu-Ve`, `Di-So`, `Tue`, `9:00`, `10.00`, `Su10:00`, a comma
missing between two spans, `Dec 25,26`. The parsed rules are then reduced to a schedule
of weekdays and their nth in the month, dates and months, public holidays, spans running
past midnight, states and comments. The page applies those rules in the reference
implementation's order, against its clock, in the time zone OpenStreetMap states on the
boundary that holds the place. What the reduction cannot hold -- school holidays,
sunrise, week numbers, years, Easter -- and what does not parse at all is kept as text,
shown and never evaluated. Measured over the 56,637 values in the Swiss places on
2026-09-30: 98.9% parse as written and 99.4% after the repair; 98.9% become a schedule
and 1.1% text, mostly prose such as *Bestellungen telefonisch oder per E-mail*.
Evaluated at twelve moments across a week and a winter, the page's schedules agree with
the reference evaluator on every one of the 56,022, except where the value is a comment
alone: `"by appointment"` is *unknown* by the grammar's own wording and *open* in the
port, and the page says unknown. Which days are public holidays is not in the archive, so
the page takes no day for one and says that the hours may differ on a holiday -- 13% of
the values have a holiday rule, nearly all `PH off`.

Typed, the details cost less than the tags did, and carry more: built from the same
`places`, the Swiss archive is 30.7 MB with raw tags (version 4) and 30.6 MB with typed
details and the identifiers (version 5), both in 77 shards. Each detail is stored as a
field number, a length and a value, so a reader skips a field it does not know, and
shards of version 5 hold them. A reader still reads versions 3 and 4, whose entries then
show no details, so the Worker can be deployed before the archive it will read.

## 5. Building it

Recipes over the collections that already exist, generation-named like every collection.
They read the points, the lines and the areas of a source, tagged as OpenStreetMap tags
them: its import, here, or Overture's features said in its tags (§9).

1. **`places` recipe (`map`).** Every named feature becomes a candidate: the normalized name,
   its alternates and `name:*` languages, the label point, the kind, the label zoom, the OSM
   identifier.
2. **`locality` recipe (`join`).** Each candidate takes its municipality from the boundary
   features already in `osm.areas`. `join` is "one feature at a time, with lookups nearby".
   This is what makes an answer read *Hauptstrasse, Wädenswil*. The municipality is the
   deepest boundary at level 8 or above, except inside a city's own boundary, which wins
   over the districts within it: Moscow is a region at level 4 and its districts are at
   level 8, so a street there reads *Москва* and not *Тверской район*. A city's own
   boundary is the one that is the same Wikidata item as the city's node, found first by a
   `join` of the nodes (`places.outline`), since a probe looks outward from a point. Such
   a boundary is not a candidate of its own: the node answers for it, and a city is one
   answer rather than a place and an administrative area. Measured on the planet of
   2026-11-16 before this: Moscow's streets read as their districts, Nairobi's as wards.
   Nairobi still does, since its county and its city are two Wikidata items.
3. **`merge`.** Candidates sharing a name, a kind and a locality collapse into one entry;
   points of interest only when they also lie within 50 m of each other (§8, what is here).
   The locality is the boundary, not its name: across the planet one name is many
   municipalities, and grouping by name collapsed every place called Springfield in a
   municipality called Springfield into one, and in Switzerland Reinach AG's streets into
   Reinach BL's.
4. **`landmarks` command.** One pass over the Wikidata dump, for what twenty wikis or more
   write about, that has a point on Earth and no population. Optional.
5. **`index` command.** Tiers, shards, the two FSTs, the postings, the directory, the archive.
   It reads `places`, and any other collection of entries named beside it (§9's addresses).
   With `--landmarks` it looks for each landmark among the entries within a kilometre of its
   point, by its name in any language and then by its `wikidata` tag; a lake or a river that
   has the tag may be further. It is left out where a town or a boundary has its name, a
   village or larger, and where a branch of the chain it is does. Of 792 around Switzerland 236 are found, and 208 with no
   `wikidata` tag on the map, as Overture's places have none; the rest are across the
   border, or are districts, battles and song contests.

   Given an archive in place of the collections, it reads the entries back out of it and
   writes it again with these landmarks: the shards cut in space and the words are copied as
   they lie, and only the places cut by name are written anew. So landmarks learnt or judged
   anew need the archive and not the planet it was built from.

Steps 1 to 3 produce an ordinary collection that `arpentry cat` prints and `arpentry info`
describes, so the existing tools inspect everything up to the archive. No new intake format,
no new dependency, and the planet build reads a PBF the pipeline already parses.

## 6. Ranking

Three terms. The build precomputes the first into the posting order; the other two run over a
few hundred candidates.

- **Prominence**, at build time: the label zoom the generalization chain already assigns,
  since the zoom at which the map first writes a name measures how much that name matters.
  Add `place=*` rank and `population` where they exist, and the kind as a weak prior.
- **Proximity**, at query time: decay in distance from the query's *anchor*, below.
- **Match quality**: exact beats whole-name prefix beats token prefix beats fuzzy, and more
  query tokens matched beats fewer.

The weights live in one place and tune without a rebuild.

**The anchor: where the reader is, when the reader is on screen.** A viewport is asked two
questions at once -- *where does the reader mean*, and *how wide a net* -- and only the zoom
answers the second. At a city the centre answers the first too, which is why panning to
Zürich and typing finds Zürich's pizzerias. At a country it answers neither: the centre is a
point in a field, and a search anchored there is answered from the field.

So a query carries two points, not one. `lon`/`lat` are where the map is looking; `at` is
where the reader is. They are different facts -- a reader in Lausanne looking at Tokyo has
both -- and the anchor is the reader's point whenever it falls within one tile's width of the
centre at that zoom, and the centre otherwise. That distance grows as the map zooms out,
which is what makes one rule cover the three cases a reader has:

| The reader | The map | The anchor |
| --- | --- | --- |
| in Lausanne | opened on them, at a street | either; they coincide |
| in Lausanne | panned to Zürich, at a city | Zürich -- they went there on purpose |
| in Lausanne | zoomed out to Switzerland | Lausanne -- they are still on the screen |

The anchor picks the shard of each tier *and* the point proximity decays from, so retrieval
and ranking agree about where the reader means by construction rather than by coincidence.

`at` is a query parameter and not the connection's own GeoIP read at the edge, so that an
answer stays a function of its URL and the edge may cache it. `/where` is where the page
gets the guess: one uncached route, answering `request.cf`'s coordinates, called once per
browser and remembered. It is also what frames the map on a first visit, at zoom 12 --
GeoIP is an ISP egress, city-accurate at best, and opening closer would claim a precision it
does not have. A reader it cannot place is not an error: the map opens on its last position
or on the world, and a search without an `at` is anchored on the centre as before.

**What and where.** `dieci lausanne` is not a name. It is a name and a place: the pizzerias
called Dieci, around Lausanne. OpenStreetMap has a `10' dieci` in Lausanne, Pully and Morges
and a `Dieci` in Vevey, and nothing called both. A search requiring every word of a query in
one name therefore answered with nothing. From Zürich it could not have done better anyway,
since the shard around Lausanne was never read.

The geocoders that answer this well agree on the shape. Nominatim assigns each word to the
name or to the address and ranks the assignments against each other with penalties.
Pelias and Photon keep a document's locality and region as fields and boost matches on
them. Carmen matches a phrase among the places and another among the points of interest,
and stacks the two only where they overlap. All of them resolve *where* by name, from an
index of places, and search *what* inside it.

So a query is read before it is searched, more than one way:

1. **The whole of it as a name**, as before.
2. **A name followed or preceded by a place**: a run of up to four words at either end,
   `dieci lausanne` or `lausanne dieci`. A comma settles the question, so `dieci, lausanne`
   is read only that way. A place still being typed waits for three letters, so `dieci l`
   does not re-anchor on a different town, and cost a cold read, at every keystroke.

A place is resolved among the places by name (§4), which finds a town anywhere, and in the
shards already open at the reader, which finds the hamlet down the road. Only a settlement
or a boundary counts, and only by its whole name or the start of it, so `lausanne` names
Lausanne and not Romanel-sur-Lausanne. The two best places across all readings are kept,
which bounds the reads. The name is then searched around each one: from the place's point,
at four zooms past the one the map writes it at (Lausanne at 7 is searched at 11, about 20
km), no deeper than 12, and in the shards of each tier within that distance rather than
only the one holding the point. The pizzeria in the next village is as likely to be across
a shard's edge as not.

Every reading's answers compete in one ranking, with two terms more:

- **`reading`**, what splitting the query costs: one step of match quality, so that
  `route de lausanne` typed out is the street in Geneva and not something beginning
  *route de* around Lausanne.
- **`place`**, what standing outside the named place costs: nothing for an entry whose
  municipality is the place, and up to 2.0, more than the widest step of quality, the
  further outside it stands. The reader said where they mean, so being there comes before
  how well the name matched. The *10' Dieci* in Lausanne goes before the *Dieci* in Vevey,
  though the second is the better match for `dieci`. The one in Pully still comes, because
  *near Lausanne* is not *only in Lausanne*, which a filter on the municipality would have
  made it.

An entry in the named place pays only the reading's cost, so a name read with a place and a
name read alone are ranked on one scale.

**Tuning any of it requires a query set first**: a fixed list of queries with expected first
answers, covering ambiguity (`springfield`, `hauptstrasse`), language (`geneva`, `genf`),
typos, natural features (`matterhorn`), and a prominent place outside the viewport. This is
the cheapest thing here to get wrong. No one can judge ranking by looking at a few results and
nodding.

It already argues with one default. `dieci` typed in Geneva finds the `10' dieci` in town in
the reader's shards. That is two answers, too few, so the words index adds the nearest shards
holding the name, and the `Dieci` in Vevey, 80 km off, goes first. At the default weights
the whole name typed out is worth 0.675 more than a word of it, and proximity is worth at
most 0.6, so no distance can put a word match ahead of an exact match of the same
prominence. Nothing showed it while only the reader's shards were read. Raising proximity
against quality (0.8 against 1.2, or 1.0 against 1.5) sets Geneva right by about 0.03,
and one step further puts Bernex before Bern. That is a knife edge and not a setting, and
the query set kept the case as a failure until the ranking is argued properly.

It passes since 2026-09-29, and not because the ranking was argued. Keeping the branches
of a chain apart (§8, what is here) gave Geneva three `10' dieci` rather than one and cut
the archive into 77 shards rather than 71, and the two nearest unread shards holding
`dieci` no longer include Vevey's, so its `Dieci` is not read at all. The question above
stands and returns with the next re-cut; a passing case is not an argued one.

## 7. Order of work

All five steps are done, for OpenStreetMap and then for Overture (§9). One came out otherwise
than planned: there is no `arpentry serve --search`. Queries are answered locally by the Worker
itself, with `npm run dev -w apps/places`.

1. **The `places` collection.** Steps 1 to 3 of §5, over Switzerland. Checked with
   `arpentry cat`: `hauptstrasse` appears once per municipality, with a locality, a label
   point and a prominence.
2. **The query set.** §6. Before the index, so we judge the index rather than admire it.
3. **The archive and `arpentry serve --search`.** Step 4 of §5 and the local server answering
   queries. Switzerland produces few shards, so this is the first version anyone can use, and
   it needs no Cloudflare.
4. **The planet build.** The same recipes over a planet PBF. Settle the tier depths from a
   histogram of entries per shard, and measure the archive against §3's estimate.
5. **The Worker.** The archive from R2, the shard cache. Measure cold start,
   reads per query, memory and the wasm slowdown against §3.

Steps 1 to 3 are the MVP.

## 8. Deferred, and what Overture would add

Overture Maps is the obvious second source, and the seam for it is step 1 of §5: a second
recipe producing the same entries. Deferring it cost nothing that could not be added, and
kept one hard dependency out of the first version. It is built since 2026-11-23, for the
map drawn from Overture and not mixed into this one (§9); what follows is the case as it
was made before that. Measured on release `2026-08-19.0`:

| | OSM, Swiss bbox | Overture, Swiss bbox |
| --- | --- | --- |
| Points of interest | 219,633 | 608,492 |
| Addresses | 2,229,602 | 5,227,280 |

Overture holds 2.8 times the points of interest and 2.3 times the addresses, and its
`divisions.hierarchies` field, populated on all 4,658,700 planet rows, would replace the
locality join of §5 with a lookup. That is the case for taking it.

Three things make it a second step rather than a first:

- **It reads from S3.** `arpentry-geoparquet` reads GeoParquet, on the `parquet` crate's
  Arrow reader, but from a file on disk; the planet's build downloads Overture's files
  first (`docs/planet.md`). Reading the bucket in place needs a blocking range source over
  `arpentry-io`'s HTTP one.
- **Its coverage has a cliff.** Addresses exist for 39 countries, missing Great Britain,
  Sweden, Ireland, Greece, Hungary, Romania and Ukraine along with most of Asia and all of
  Africa. Streets derived from them inherit the holes, and `places` holds businesses only:
  searching it for `Matterhorn` returns hotels, because the mountain lives in `base/land`.
  A full Overture gazetteer therefore needs `divisions`, `places`, `base` and
  `transportation`, not three themes. That is a heavier build than one PBF: 350,469,378
  transportation segments, of which 94,291,491 are named, plus 472,797,160 addresses and
  73,631,092 places, read from S3 rather than from a local file.
- **Its entries are not the map's features.** They carry GERS identifiers, stable across
  releases and better than OSM ids for that reason, but unrelated to what the tiles draw.
  Mixing the two sources raises the deduplication problem that §4's last paragraph avoids.

Also deferred:

- **Address resolution.** OSM carries 2,229,602 `addr:housenumber` features in Switzerland.
  An address is not a gazetteer entry: there are two orders of magnitude more of them, and a
  prefix query should never return one. So addresses hang off the street entry as a sorted
  housenumber-to-point structure, reached only when a query parses as *number + street*.
  The Overture gazetteer does the simpler thing first, an entry per address (§9), and what
  it costs there is the measure of what this structure would save.
- **What is here.** Built on 2026-09-29, for a reader who clicks the map rather than
  types: the named point of interest nearest the click, within 40 px of it at the zoom
  clicked, or nothing. It needs no new structure. The spatial shards are already cut in
  space, the directory says how far each lies from the click, and each record leads with
  its point and kind, so a shard is scanned without decoding a name. Shards are read
  nearest first and the reading stops once the next lies further than the nearest entry
  found, which makes the answer exact at one read or two, and at most eight at a zoom
  where 40 px spans a country. `/{generation}/here?lon,lat,z` answers it beside
  `/search`.

  A click on something the map draws -- an icon, a summit, a place's name -- is answered
  with that thing, not with whatever lies nearest the pixel. The tiles carry no feature
  identifiers: the basemap leaves them out, since they would make every tile about a fifth
  larger and nothing drew with them. They carry the name, which is the label, and where
  the feature is drawn, and a name is what the merge groups entries by, so
  `/here?…&name=` answers with the nearest entry going by that name within 150 m of where
  it is drawn (`Index::named`). Measured on 2026-09-29, that finds 97.1% of the named
  features drawn in Lausanne and 95.3% in Zürich, no entry lying further than 74 m from
  its icon; the rest are things the gazetteer does not index, and the page answers them,
  as it does a feature drawn without a name, from what the tile says -- which is little
  more than what it is, and still the thing clicked.

  Whatever is chosen, by a click or from the list, is described at once in the panel beside
  the search box, not in a popup on the mark: a popup covers what is around the place, is
  cut off at the edge of the screen and closes at the next click, and for a search answer
  it opens while the map is still flying there.

  It asked one thing of the merge. Candidates sharing a name, a kind and a municipality
  were one entry, which is right for a street's segments and wrong for the branches of a
  chain: 511 Coops, 270 Migros and 263 Denner were folded into the one per town that
  survived, and a click beside any other found nothing there. A point of interest is now
  one with another only within 50 m of it. Of those sharing a name and a town with another,
  half lie within 10 m of the nearest -- a shop mapped as a node and as its building, a
  stop once per platform -- and three in four within 50 m; the rest spread to kilometres.
  That keeps 19,248 more points of interest (220,036 to 239,284) and grows the Swiss
  archive by 2% (30.0 MB to 30.7 MB). A search for a chain now lists its branches, the
  nearest first, where it listed whichever one the merge kept.
- **Reverse geocoding.** Nearly free when wanted: the packed Hilbert R-tree in
  `arpentry-index` that every collection already carries, plus point-in-polygon against the
  boundaries. It is a spatial query, not a text one, and it shares only the entries.
- **Wikidata prominence.** The landmarks (§4) take theirs from how many wikis write about
  them, for who gives their name. QRank publishes trailing-year Wikimedia pageviews per
  entity as one CC0 CSV, a finer measure of the same. Only 5.1% of named Swiss features carry
  a `wikidata` tag, so either refines the top of the distribution and does nothing for the
  tail.
- **Transliteration.** Finding `Kyiv` for `Київ` needs a build-time expansion of the key set,
  not a query-time trick, and it grows the FST.
- **More of what and where.** A street as the place (`coop avenue de la gare`), whose
  surroundings are small and whose name repeats across towns. More than one place level
  (`dieci, lausanne, vaud`), where the phrases after the second are not yet read. And the
  whole parent chain of an entry as context terms, Nominatim's address vector, which would
  let `dieci ouchy` count the quarter as well as the municipality. Ouchy is itself a place,
  so re-anchoring on it already covers most of that.
- **Concurrent reads.** A query naming a place for the first time costs a few cold reads,
  awaited one after another because the crate assumes no runtime. The Worker measurements
  of §7 step 5 decide whether joining them is worth a dependency.

**Prior art to read first.** `cairn-geocoder/cairn` is an offline geocoder in Rust with
autocomplete over OSM, Who's On First and OpenAddresses. `brad-richardson/overture-geocoder`
does forward and reverse geocoding on Overture in Rust on Workers over R2. Neither is mature
and nothing mature is edge-native, but an afternoon reading them beats a week rediscovering
what they settled.

## 9. The Overture gazetteer

The map comes in two flavors, one drawn from OpenStreetMap and one from what Overture Maps
publishes, and each is searched through a gazetteer of its own source: neither borrows from
the other. The Overture flavor's is built by the same recipes, since they read tags and
`arpentry-basemap` already says Overture's features in OpenStreetMap's tags
(`tagged.points`, `tagged.lines`, `tagged.areas`). A road is a `highway` there too, a peak
`natural=peak`, a canton a `boundary=administrative` area at level 4, so the classification,
the prominence, the locality join and the merge are §5's, unchanged. Three things no tag
says differ, and the recipes take them from the source they are given
(`arpentry_gazetteer::Origin`):

- **What an entry's identifier is.** No OpenStreetMap element stands behind an entry, and
  the import does not keep Overture's own identifier (GERS, a UUID, which a 64-bit number
  could not hold anyway). The identifier is the feature's position in the import, shifted
  left by two with 3 in the low bits. OpenStreetMap's import keeps the element's kind
  there, 0 to 2, so an Overture entry is never taken for an element. It tells the entries of
  one build apart and means nothing in the next. The link an entry does keep is `wikidata`, where Overture
  gives one: on its divisions, and on what its base theme took from OpenStreetMap.
- **How a place and its outline are one thing.** OpenStreetMap gives a node and its
  boundary one Wikidata item. Overture gives an area the identifier of its division, which
  the import does not keep, and a town is often two divisions: Lausanne the `locality`, a
  point, and Lausanne the `localadmin`, the commune's area. So a point is paired with the
  area of its name at its level, a country's, a region's or else a municipality's. A
  region's point and its area are paired as well, where OpenStreetMap leaves the two apart:
  every Overture region is both, and Vaud would be two answers.
- **Where the addresses are.** Overture publishes them as points of their own, so each is
  an entry: named as its country writes it, `Avenue de la Gare 12` or `12 Rue de la Gare`,
  of the kind `other`, at prominence 17, past every street, with its municipality from the
  same join. Typed either way round it is found, since a query matches a name's words in
  any order. An address said again within 10 m, the flats of one building, is one entry.
  They are a collection apart, `places.address`, which `index` reads beside `places`: the
  merge holds every candidate at once, and nothing about an address needs merging.

A listing whose category the map has no icon for, a plumber or a law firm, is no feature
of the map. It is tagged `_listed` with Overture's word for it, which no layer draws by,
and is a point of interest here: found by its name, in no tile. A listing counts when
Overture's confidence in it is 0.7 or more and it does not say it has closed.

**Measured** on release `2026-11-18.0` cut to 6.0,46.1,7.3,47.0, against the Vaud extract
of OpenStreetMap, both counted inside 6.45,46.51,6.85,46.75, which lies within the canton:

| Kind | OpenStreetMap | Overture |
| --- | --- | --- |
| Places | 896 | 367 |
| Administrative | 49 | 31 |
| Streets | 6,122 | 6,169 |
| Natural features | 325 | 334 |
| Points of interest | 8,070 | 16,299 |
| Other | 1,352 | 2,427 |
| **Entries of `places`** | **16,814** | **25,627** |
| Addresses | none (60,124 features with a number) | 100,439 |

Over the whole cut the Overture gazetteer is 179,643 places and 774,681 addresses: 954,324
entries in 136 shards, 31.5 MB, of which the places alone are 34 shards and 8.6 MB. The
Vaud extract of OpenStreetMap gives 96,921 entries in 19 shards, 5.4 MB.

**What it has that OpenStreetMap's lacks.** Twice the points of interest: of the 14,511
listings Overture is confident of in the box, a third (4,772) are of a kind the map draws
and two thirds are found by name only. And the addresses, which Overture takes from the
registers of Switzerland and of France through OpenAddresses, where OpenStreetMap has six
in ten as many and none as an entry.

**What it lacks.**

- *Opening hours.* Overture publishes none, so a listing's card has no hours.
  Until 2026-11-25 the import also left out a listing's websites,
  phones, emails, brand and address, so that of the 16,299 points of interest 117 had a
  website and 72 their hours, all of them features Overture's base theme took from
  OpenStreetMap, against OpenStreetMap's 2,680 websites, 2,554 hours and 1,842 phones. It
  now keeps them as OpenStreetMap tags them (`website`, `phone`, `email`, `brand`,
  `brand:wikidata`, and the first address as `addr:street`, `addr:postcode` and
  `addr:city`, the street and number on one line as Overture writes them), so the card
  reads them as it reads OpenStreetMap's. How many listings carry them is to be measured
  on the next build. Their social links are left out: no card shows one.
- *Small places.* 367 against 896: Overture's divisions stop at the hamlet, and
  OpenStreetMap also names the isolated dwellings and the named spots of the countryside.
- *Links.* 343 entries carry a Wikidata item against 670, since a listing has none; the
  items archive is built from those the same way.
- *An address's post code and town.* Overture says both; the import keeps the number, the
  street and the country. The entry's municipality is the join's.
- *Time zones.* Overture's divisions state none. Nothing reads one yet, there being no
  hours.
- *Coverage.* Overture's addresses exist for some forty countries (§8); elsewhere the
  gazetteer has the streets and no numbers.

**What it costs on the planet.** The recipes are joins, a feature at a time, but for the
merge, which has to see every candidate of `places` before its first entry is known, as it
does for OpenStreetMap. It held them, and its entries until the last was made: 304 MB for
the cut's 291,243 candidates, a kilobyte each. Since 2026-11-24 it holds of a candidate
what it is grouped and ordered by, 48 bytes and its name, reads the candidates of a group
again when its turn comes, and hands its entries on as they are made: 86 MB, of which 8
are there before it starts and the rest is mostly the writing of the 179,643 entries,
which every recipe pays. The collection is the same, byte for byte. At that the planet's
150 to 200 million candidates are under 60 GB, where they were over 200. The addresses do
not pass through it. The index is the other holder: `arpentry_search::build` keeps
every entry it is given until the shards are written. It kept them several times over
while cutting them, 7.4 GB for the cut's 954,324 entries, then once, cut where they lie,
1.2 GB: about 1.2 kB an entry, of which 656 bytes were the entry before its strings,
nearly all of them details an address has none of. Since 2026-11-23 it keeps of an entry
the record its shard stores and 16 bytes to cut and sort it by, and each word once with
the shards it occurs in. For the cut that is 69 MB of records, 76 bytes an address and 57
a place, and 15 MB of keys; the build peaks at 131 MB of its own, 137 bytes an entry, and
at 255 MB resident, the rest being the 128 MB of the two collections it reads, which are
mapped files the system gives back when it needs to. The archive is the same, byte for
byte. Spilling the records to a temporary file instead was measured too: 81 MB of its
own, for a file of 73 bytes an entry beside the archive and a read for every record, so
it is not what was kept. At 137 bytes the planet's 550 million entries, 450 million of
them addresses, are about 75 GB on a server of 503, so its archive can be built from
`places.address` beside `places`.
