# Describing what OpenStreetMap links to

A proposal for the card a reader sees once they have chosen a place. OpenStreetMap does not
describe a castle; it says which Wikidata item does. How should the map answer *what is
this?* from the items its features link to?

It is built and served by `apps/places` (§8). The map deployed is Overture's, and its archive,
`planet-overture.items`, is built the same way from the items Overture's features link to, of
which there are fewer (`docs/search.md` §9). The figures below are OpenStreetMap's.

The corpus is the Wikimedia projects as OpenStreetMap references them. The archive is
designed for the planet and built from the planet's dumps, for Switzerland as for the
world: one pipeline, no second way in. Every number below is measured on 2026-10-04:
Swiss figures from `data/switzerland-latest.osm.pbf`, planet figures from taginfo, item
sizes from a sample of 48 Swiss items, dump sizes from `dumps.wikimedia.org`.

## 1. The problem

A feature links to Wikimedia through a handful of keys. `wikidata` and `wikipedia` name the
feature itself. The others name something related: `brand:wikidata`, `operator:wikidata`,
`network:wikidata`, `species:wikidata`, `subject:wikidata` for a memorial, and
`name:etymology:wikidata` for whom a street is named after. `wikimedia_commons` names an
image or a category.

The gazetteer already carries the first few as identifiers (`docs/search.md` §4), and the
card links out to Wikipedia, Wikidata and Commons. A link is not a description. The reader
wants to see, in their own language and on the card itself: what the thing is, a picture of
it, when it was built, whom the street is named after, which tree this is.

`docs/serving.md` §4 settles the constraint, as it did for search: an immutable archive on
R2, a Worker over it, the generation in every URL. Asking Wikidata live at every click would
make the card depend on a service the map does not run, at a rate the map does not control,
and make what a generation shows change between two clicks. So the descriptions have to be
an archive, built with the map and read the way the tiles are.

## 2. The corpus

**Switzerland.** 176,640 features carry at least one Wikimedia key. Between them they name
39,474 distinct items.

| Key | Features |
| --- | --- |
| `wikidata` | 66,618 |
| `name:etymology:wikidata` | 29,768 |
| `network:wikidata` | 29,560 |
| `operator:wikidata` | 24,809 |
| `brand:wikidata` | 23,187 |
| `wikimedia_commons` | 21,995 |
| `wikipedia` | 15,360 |
| `owner:wikidata` | 2,567 |
| `species:wikidata` | 857 |
| `subject:wikidata` | 711 |

**The planet**, from taginfo:

| Key | Uses | Distinct values |
| --- | --- | --- |
| `wikidata` | 4,460,636 | 3,360,353 |
| `operator:wikidata` | 6,164,030 | 33,088 |
| `brand:wikidata` | 2,928,796 | 21,396 |
| `name:etymology:wikidata` | 1,995,314 | 137,039 |
| `network:wikidata` | 1,542,785 | 3,542 |
| `species:wikidata` | 538,980 | 5,000 |
| `subject:wikidata` | 105,613 | 34,777 |
| `wikipedia` | 2,326,692 | 1,541,712 |
| `wikimedia_commons` | 405,695 | 365,649 |

At most 3.6 M items, and two populations that behave nothing alike. A feature's own
`wikidata` is nearly one to one: 1.3 uses per item, read when that one place is chosen.
Brands, operators, networks and species are the opposite: about 63,000 items carry 11.2 M
uses, six in ten of all references, and the same few are read by every reader in every
city. §4 lays the archive out for both.

**What an item costs.** An item as Wikidata serves it averages 13.2 KB of JSON, nearly all
of it labels in three hundred languages, claims nobody shows, and references. Trimmed to
what the card shows (§3), it averages 531 bytes. Switzerland is then about 21 MB of records
and the planet about 1.9 GB, before compression. Compressed in blocks they come to far less:
the Swiss archive is 2.2 MB, some seventy bytes an item, because the descriptions repeat --
*municipality in the canton of Vaud, Switzerland* a few hundred times over.

**Images.** 31 of the 48 sampled items have an image (P18). All 31 files state their
licence in Commons' structured data (P275), and 22 state their creator (P170); the rest
name an author only in the file page's text.

## 3. What a record holds

An admission, as the gazetteer's details are: what the card shows, and nothing it does not.

- **Labels and descriptions** in the map's languages, and in `mul`, Wikidata's
  language-independent label. The languages are a parameter of the build; for Switzerland,
  `de`, `fr`, `it`, `rm` and `en`.
- **Wikipedia titles** in the same languages, so the card can link an article when the
  feature names only an item, which 78% of Swiss features with an item do.
- **A picture of each role**: the item's image (P18), its logo (P154) and its coat of arms
  (P94), the best-ranked of each, with the file's licence and its creator as Commons states
  them (§5, step 3). The page chooses: a logo beside a brand, a photograph or a coat of
  arms at the head of a place's card. A feature's own `wikimedia_commons` file is not here,
  because the archive is keyed by item and two features of one item can name two files.
- **Facts whose value is a literal**: inception (P571), population (P1082) with its date,
  birth and death (P569, P570) for whom a street is named after, scientific name (P225) and
  common name (P1843) for a species.

**No fact whose value is another item.** "Instance of castle", "architect Le Corbusier",
"heritage of national significance": each would need the label of a second item, and a
second pass over the dump to find it, because which items are needed is only known once
the first pass is over. And each says what the card has already: the feature's own tags say
what it is, OpenStreetMap carries `heritage`, and the description says the rest. Wikidata
describes Chillon as a *castle in Veytaux, Switzerland*; the card needs no class hierarchy
to say so. Leaving these out defines the second pass out of existence.

**But the items that say they are at a place.** The other way round, a statement whose
value is a place the map links to -- *Montreux Jazz Festival*, `P276 location = Montreux`
-- needs no second pass: the places are known before the pass begins, and the festival's
own line holds its label, its article and its picture. A place's record lists the best of
them, and each is a record of its own (§12).

Records are stored as what they mean, as the details are: a date as a date with its
precision, a population as a number, a licence as one of the licences the code knows. Each
field is a field number, a length and a value, so a reader skips a field it does not know
and the record can grow without a new reader.

## 4. The archive

**Keyed by the item's number.** The gazetteer already stores an item as a number
(`crates/arpentry-gazetteer/src/details.rs`), so the key reaches the page with no lookup in
between.

**Records in blocks, blocks found by a thumb index.** Records are sorted by number and cut
into blocks of 32 KB before compression, each compressed whole with gzip. A directory holds
each block's first item, offset and length as fixed 24-byte slots, the shape of the search
archive's directory, and is read whole when the archive is opened. Finding a block then
costs no read and fetching it costs one.

Why blocks and not one range per record: a directory entry per record is 3.6 M entries for
the planet, tens of megabytes, which would need leaf directories and their extra round
trips. A directory entry per block is under 100,000 entries and two megabytes, held in the
isolate. Reading ten kilobytes to show five hundred bytes costs nothing that matters on R2.

**Two sections, because the two populations of §2 want different blocks.** Sorted by
number alone, a block would hold one brand read in every city and thirty items read once a
month, and the cache would keep thirty cold records to keep one warm one. So the items
referenced by four entries or more -- the brands, operators and networks, by their
numbers -- are written first, in a section of their own, sorted by number; the rest follow
in a second. On the planet the first section is about 30 MB, whose blocks stay warm. The
directory holds the shared items' numbers, so a lookup knows which section to read before
it reads anything.

**Immutable, and named by its generation**, as the tiles and the gazetteer are. It is an
object of its own in the bucket, with its own generation, its R2 object tag, uploaded by
`scripts/upload.sh` like the others.

## 5. Building it

Everything here runs on the build machine, once per build, after the collections exist.
Nothing in this section runs on Cloudflare, and nothing asks a Wikimedia API.

**What is downloaded.** Two JSON dumps, each one entity per line, the identifier in the
first few bytes, and two of Commons' table dumps, one row per line:

| Dump | gzip | bzip2 | Holds |
| --- | --- | --- | --- |
| `wikidatawiki/entities/latest-all.json` | 156.3 GB | 103.3 GB | every Wikidata item |
| `other/wikibase/commonswiki/latest-mediainfo.json` | 78.7 GB | 60.9 GB | every Commons file's structured data, with its title and page |
| `commonswiki/latest/commonswiki-latest-linktarget.sql` | 2.2 GB | | which number names which category |
| `commonswiki/latest/commonswiki-latest-categorylinks.sql` | 12.6 GB | | which page is in which category |

The files read on 2026-10-04 are dated 2026-09-29. Both are published weekly. The gzip
files are the ones to take: `flate2` already decompresses for the workspace, and gzip
decompresses several times faster than bzip2, so the smaller download would cost a new
dependency and a slower pass. They are kept on the build machine and reused by every build
until the next ones are published, so a Swiss build and a planet build read the same files.

Together they are 250 GB, in the order of the planet PBF the planet build reads anyway.
For a Swiss build it is a large download to keep 39,474 items, and it is accepted for the
sake of having one pipeline: a Swiss build fed by the API and a planet build fed by dumps
would be two pipelines that disagree in ways only the planet would show.

1. **Collect the references.** Read the identifiers of the entries the gazetteer is built
   from, the `places` collection: the item each entry is, and the items of its brands,
   operators, networks and namesakes. Every value of a `*:wikidata` key is kept, not only
   the first. Only what a card can reach is kept: an item no entry links to is an item no
   reader will ask for. The result is how many entries use each item, which says both
   whether a line is wanted and which section it goes in. On Switzerland, before the
   gazetteer carried networks and namesakes, that was 29,476 items.
2. **Read the Wikidata dump, once.** For each line, read the identifier from its first
   bytes and test it against the references. Only lines that pass are parsed, about one in
   thirty for the planet and one in three thousand for Switzerland, so the pass costs the
   decompression and little else. A kept item is trimmed to its record (§3) at once. The
   files its pictures name join the file set. A line that is wanted and does not parse is
   counted and skipped, never a reason to abandon the pass. Measured on the dump's first
   30 MB, 219 MB of JSON: the pass reads about 1 GB of decompressed JSON a second, so the
   whole dump, about seven times its gzip size, is a matter of tens of minutes.

   A line not referenced is looked into as bytes for an item related to a place (§12): a
   sitelink to an edition in the map's languages, after `"sitelinks":`, and a key of one of
   the relations. Only the lines that hold both are parsed.
3. **Read the Commons dump, once.** The same, keyed by the file's title. A kept file
   yields its licence, from P275, which must be one the code knows -- the Creative Commons
   licences, public domain marks and a few others, a closed list compiled in -- and its
   credit: the author's name (P2093) or Wikimedia username (P4174) qualifying its creator
   (P170). A file whose licence is not one the code knows is dropped from the record, and
   the card shows no image rather than one it cannot credit. A creator that is itself an
   item is credited by the link to the file page; such files are mostly old works in the
   public domain. Measured: about 2 µs a line to read a title and test it.

   A file whose structured data states no licence and no status is kept aside by its
   page, which its structured data is named after (`M76` is page 76).
4. **Read the categories, for the files that state nothing.** A licence template in a
   file page's text files the page in a category, and a logo states its licence no other
   way: `{{PD-textlogo}}`, lettering too plain to hold a copyright, on every one of the
   forty-three logos the sixty brands Swiss features use most name -- Migros, Coop, SBB,
   Swisscom. So the link targets are read for the number of each category that names a
   licence (`PD_textlogo`, `CC-BY-SA-4.0` and the like, a closed list beside the
   licences), and the category links for the pages kept aside that are filed in one. Such
   a file is shown under its category's licence, with no credit but the link to its file
   page, which holds the attribution.

   The list of licences is what 4,000 random Commons files state, surveyed on 2026-10-04:
   CC BY-SA 4.0 on 930, CC BY-SA 2.0 on 445, CC BY-SA 3.0 on 405, CC0 on 252, CC BY 4.0
   and 2.0 on about 220 each, GFDL 1.2 on 155, and a long tail. 826 say public domain by
   their status, and 560 state neither a licence nor a status. Wikidata's images are better
   kept: all 31 of the Swiss sample's stated a licence.
5. **Write the archive.** The records in two sections, each sorted by number, in blocks;
   the directory; the header. Then the report: items referenced and found, pictures named
   and shown, lines unread, blocks, bytes.
6. **Upload.** `scripts/upload.sh <name>.items`, beside the tiles and the gazetteer.

**What goes missing.** An item merged into another is a redirect, and the dump does not
hold redirects; an item created after the dump is not in it either. The report counts both
under *missing*. The redirects could be resolved from `wikidatawiki-latest-redirect.sql.gz`
(37 MB) and the page table it points into, `wikidatawiki-latest-page.sql.gz` (3.6 GB),
still from dumps -- but the Swiss build misses 151 items of 30,957, half a percent, which
is not worth a third pass.

**The Swiss build**, on 2026-10-05 from the JSON dumps of 2026-09-29 and the table dumps of
2026-10-03, on a 10-core Mac:

| | |
| --- | --- |
| Items linked to by the places | 30,957 |
| Found in the dump | 30,806 |
| Pictures the items name | 22,534 |
| Shown | 20,413 (91%), 929 of them by their categories |
| Archive | 2.2 MB in 225 blocks |
| Time, all four passes | 37 minutes |

It took three builds to get there. The first knew no French or German port and read no
categories, and showed 19,149 pictures; adding the six ports a sample of what it dropped
named brought 335 more, Lausanne's photograph among them. That left the logos: of the sixty
brands Swiss features use most, 9 had one shown. Reading the categories brought 929
pictures more and the logos to 49 of 59 -- Migros, Coop, the SBB, Starbucks. The two table
dumps cost a minute of the pass. What is still not shown names no licence anywhere this
build looks, or a licence on neither list.

## 6. Serving it

The Worker gains two routes, under the generation of the items archive, which the page
learns from `/items.json` as it learns the gazetteer's from `/search.json`.

| Route | Worker reads | Cached |
| --- | --- | --- |
| `/{generation}/items/Q{n}.json` | the record's block from R2, one range read | the last sixteen blocks inflated in the isolate; the response at the edge, `immutable` |
| `/{generation}/items/Q{n}/{role}/{width}` | the record, then the thumbnail from Wikimedia | at the edge by file and width, for 30 days; a failure for a minute |

`role` is `image`, `logo` or `arms`. An item the archive does not hold is a 404 under the
generation, cached as long as the generation is.

**Thumbnails come through the Worker, not straight from Wikimedia.** A card with a picture
on most places would otherwise make the page depend on Wikimedia's servers at every view,
and tell Wikimedia the address of every reader who opens a card. Through the Worker,
Wikimedia sees one request per file, width and Cloudflare data centre for as long as
the cache holds it.

**Only the image a record names.** The route takes an item, not a file name, so the Worker
proxies the files the archive holds and nothing else. It is not an open mirror of Commons.

**Only standard widths.** Wikimedia now renders thumbnails at a fixed ladder of widths --
20, 40, 60, 120, 250, 330, 500, 960, 1280, 1920 and 3840 pixels -- and answers any other
with an error. Measured: a direct thumbnail at 330 pixels answers 200 and weighs 68.5 KB;
at 400 it answers 400. The Worker serves 120, 250, 330, 500 and 960, and a URL naming any
other width names nothing.

**Through `Special:FilePath`, not a thumbnail path.** The direct path to a thumbnail is
built from a hash of the file name, and its host moved this year from
`upload.wikimedia.org` to `thumb.wikimedia.org`. `Special:FilePath/{file}?width={w}` is
the stable entrance: it redirects to wherever the thumbnail lives, and rounds a width up to
the ladder. The Worker follows the redirect, which is one more request on a miss and none
on a hit. The archive stores the file name only, so where Wikimedia keeps its thumbnails
stays Wikimedia's business. Every request to Wikimedia carries a User-Agent naming the map
and a contact, as their policy asks.

**What the card must show beside an image**: the licence, the credit, and a link to the
file page, which holds the full attribution.

## 7. Where the code goes

A new crate, `arpentry-wikidata`: the reference set, the two dump readers, the record
codec, the archive's writer and its reader over `AsyncReadAt`. It stands alone behind a
small interface -- item numbers and two dumps in, an archive out; an item number in, a
record out -- which is the test `docs/design-principles.md` sets for a crate. It knows
nothing of collections: `arpentry wikidata` reads the places and hands it the numbers.

`Shelves` stays where it is. What the two archives share is a binary search over sorted
first keys, a few lines; moving it would put a crate between them to save less than it
costs to depend on.

The gazetteer carries `name:etymology:wikidata` and `network:wikidata` among its
identifiers, and keeps every value of a key that holds several, as one field per value.
That needs no new archive version: a reader of version 5 skips the new fields by their
length, and keeps the last of several brands where it kept the only one. The answer
writes each as a list, `"brand": ["Q7"]`.

## 8. Order of work

Done: the crate, `arpentry wikidata` and `arpentry item`, the gazetteer's identifiers, the
Worker's routes, the card, the Swiss build from the whole dumps (§5), and the planet's.

**The planet build**, on 16 November 2026 by `scripts/planet` (`docs/planet.md`), from the
planet's 69.5 million places and the dumps of 9 November and 1 October:

| | |
| --- | --- |
| Items linked to by the places, found | 2,739,265 of 2,748,937 |
| Related items kept | 480,907, at 153,683 places |
| Pictures shown | 1,470,377 of 1,549,847, 39,258 of them by their categories |
| Archive | 220 MB in 20,419 blocks, 3,220,172 records |
| Time, all four passes | 50 minutes, on one core |
| Memory at its peak | 11.1 GB |

It settles what §4 left to the real distribution: neither the block size nor the shared
section's threshold needs to change. A block compresses to 11.5 KB at the median and 16 KB
at most; the directory is 490 KB, a quarter of what §4 allowed; and the shared section,
50,598 items in 679 blocks, is 9 MB where §4 expected 30.

## 9. Decisions

- **Dumps only.** Switzerland and the planet are built by the same steps from the same
  files. No Wikimedia API is asked at build time.
- **gzip, not bzip2.** Faster to read, and no new dependency.
- **No fact whose value is an item.** It would cost a second pass and say what the tags and
  the description already say.
- **But the items whose statement names a place**, the best twelve of each, by sitelinks.
  They are what OpenStreetMap does not map and a reader asks about (§12).
- **Two sections.** The shared vocabulary is 2% of the items and 60% of the references.
- **Images proxied, not copied.** Copying a million thumbnails into R2 at build time would
  be cheap to store and impolite to fetch. Proxying fetches only what readers open.
- **No image without a licence the code knows.**

## 10. Deferred

- **Wikipedia's text in the archive.** Served live since 2026-10-05 (§11). Built from the
  search index dumps instead, which moved in 2026 from `other/cirrussearch/` to
  `other/cirrus_search_index/`, it would cost Wikipedia nothing per reader and freeze the
  text with the generation; whether those dumps still carry the text is to be checked.
- **Species on trees.** Most `species:wikidata` features are unnamed trees, which never
  enter the gazetteer, so a click does not reach them. That waits until a click can resolve
  a feature in a tile.
- **Copying thumbnails into R2 as they are first read**, if Wikimedia ever limits what the
  proxy may ask.

## 11. What is around a place

A reader standing somewhere wants more than the card of one thing: the school, the museum,
the castle and the history of the streets around them, described in full. `/{generation}/around`
answers it, under the gazetteer's generation, as one request whose answer arrives in parts.

| Source | Says | Costs |
| --- | --- | --- |
| The gazetteer, `Index::around` | every entry within the radius, nearest first | the shards an isolate holds, or a read per tier |
| The items archive | what Wikidata says of each, and of its brand, operator, network and namesake | a block read per item not held |
| Wikipedia, live | each place's article in full, and its namesake's, cut at its headings | a request per article, six at once; none for a week after |

The answer is lines of JSON. The first holds the places and their items, and how many
articles follow; each article is a line of its own, in the order Wikipedia answers, saying
which places it describes -- `subjectOf` the places it is about, `namesakeOf` the streets
and squares named after it. An article that cannot be had is a `missing` line, not a
failure. Measured with `wrangler dev` on the Swiss archives, 600 m around the Riponne in
Lausanne with streets included: 200 places and 54 items in the first line at 30 ms,
17 articles over the next 3.9 s, and all 17 in 30 ms once kept at the edge.

**Why live, when §1 refused it for the items.** The same reasons the pictures are proxied
(§6): the text is CC BY-SA prose edited daily, a reader asks for few of the 1.5 M articles
OpenStreetMap links to, and through the edge Wikipedia sees one request per article and
data centre a week. The article names the revision it was read from and its licence, so a
page can credit it. Only the article an item or a feature names is asked for: the language
goes into a host name and the gazetteer's comes from a tag anyone can write, so it must be
an edition's subdomain or nothing is asked.

**Which articles.** A place's item's, in the first edition the reader asked for (`lang`),
else the one the feature is tagged in, else the first the record has; and its namesake's,
which is where a neighbourhood's history is written down -- *Rue Pierre-Viret* is the
reformer's article. Not a brand's or an operator's: twenty shops would ask for Migros
twenty times, and its description and logo are in the first line already. Streets are left
out unless `kinds` names them, since a town holds them by the hundred.

**What bounds it.** A radius of at most 5 km, at most 200 places, at most 40 articles: a
Worker on the free plan may make fifty requests to the Internet while answering one.

**And what is in an area.** `/{generation}/within?bbox=west,south,east,north` answers the
same way for a box, usually what a screen shows. Not as another shape of `/around`, because
it is another question: an area has no point to be near, so its places come the most
prominent first -- the order the map labels in -- and those of one prominence from the
middle outwards. That order is the archive's own, every entry of a tier being more
prominent than every entry of the next, so `Index::within` reads the tiers in it and stops
after the first that fills the answer. Its cost is bounded by shards read, at most 16, and
not by the size of the box, which therefore has no cap: measured with `wrangler dev`,
Switzerland whole answers in the time Lausanne's centre does, from the wide tiers alone.

What it shows at that scale is what the gazetteer holds, and it shows a flaw there: 130 of
the 200 most prominent entries in Switzerland's box are sections of the national border,
`Italia - Schweiz / Suisse / Svizzera` once per municipality it runs through. A way tagged
`boundary=administrative` is classified as an entry of its own (`arpentry-gazetteer`'s
`classify`), where it is a segment of the boundary relation, which is the entry. Leaving
such lines out is a rebuild of the gazetteer, and it would mend the search's answers too.

## 12. What Wikidata places here

OpenStreetMap links Montreux to its item, Q69354, and nothing in Montreux to the Montreux
Jazz Festival: a festival is not a feature. So what the services said of Montreux left out what
Montreux is known for. Wikidata knows: the festival's item,
Q669118, says `P276 location = Q69354`. Every item that says it is at a place the map
links to is what this section adds -- a festival, a championship, a company's seat, a novel
set there -- read from the same pass over the same dump.

**Why Wikidata's statements and not Wikipedia's links.** *What links here* to *Montreux*
is every article that mentions the town, the biography of someone who spent a summer there
as much as the festival, in each edition apart, from `pagelinks` dumps of tens of
gigabytes. The categories (`Category:Montreux`) are per edition too and a tree to walk.
Wikidata says the relation once, in no language, with what it is: held there,
headquartered there, set there.

**Which relations.** As the properties are named in `arpentry-wikidata`'s `dump`:

| Property | Relation |
| --- | --- |
| P276 location, P131 located in the administrative territorial entity | `location` |
| P159 headquarters location | `headquarters` |
| P740 location of formation | `founding` |
| P840 narrative location | `setting` |
| P915 filming location | `filming` |
| P1071 location of creation | `creation` |

Only the best-ranked statements, as for every other fact. Not birth and death (P19, P20):
asked of Wikidata on 2026-10-08, 131 people with an article in English, French or German
died in Montreux and 70 were born there, and a person is written about in more languages
than any festival -- ranked together, they would crowd out of a town what happens there for
who passed through it. They are a relation to add apart, ranked apart, when a reader asks
for them.

**Which items.** One that no feature links to -- an item the map links to is answered
already, through its feature: Montreux's railway station and Clarens say `P131 Montreux`
too -- and that has an article in one of the map's languages, since an item a reader can
read nothing about is a name. Of those, each place keeps the twelve that the most wikis
have a page about, the older item first among equals so that the order of the dump does not
choose. Asked of Wikidata on 2026-10-08, Montreux's first are the festival (28 wikis), the
Institute for Global Policy (16, founded there), the 2015 European Fencing Championships
(12) and the Fédération Internationale de Roller Sports (11, its seat).

**In the pass.** A line not referenced is tested as bytes before it is parsed: a sitelink
to an edition in the map's languages, looked for after `"sitelinks":`, which is the last
object of a line, and a relation's key, looked for before it. Most items have no article
in any of the map's languages -- scholarly articles, genes, stars -- and are passed over at
the cost of the search. A line that passes is parsed as a referenced one is, and offered to
each place it names; a place keeps its best twelve as they come, and an item no place keeps
any longer is let go, so the memory held is bounded by the places, not by the dump.

**In the archive.** A place's record gains a field, `related`, one value per item, best
first: the relation, the item's number, and its labels and descriptions in the map's
languages -- what a list of them needs, so that listing a town's festivals costs no read of
their records. A reader of the version before skips the field by its length, as §3
promised. The related items are records like any other, in the second section, with their
pictures licensed by the same Commons pass.

**In the answers.** `/around` and `/within` read, after a place's own
article and its namesake's, the articles of its first three related items, within the same
budget of articles: the first places' first, so the town a reader looks at gives its
festival before the tenth café gives its own article. An article line says so in
`relatedTo`, `[{"place": 0, "relation": "location"}]`, beside `subjectOf` and
`namesakeOf`.

**The Swiss build**, on 2026-10-08 from the same dumps as §5's, on the same Mac:

| | Before | With related items |
| --- | --- | --- |
| Items linked to by the places, found | 30,806 | 30,806 |
| Related items kept | | 8,425, at 2,956 places |
| Pictures shown | 20,413 | 24,784 |
| Archive | 2.2 MB in 225 blocks | 3.8 MB in 385 blocks |
| Time, all four passes | 37 minutes | 43 minutes |
| Memory at its peak | | 58 MB |

The test of a line's bytes keeps the Wikidata pass to what decompression costs: six
minutes more for a terabyte read. Montreux keeps the festival first, then the Institute for
Global Policy, EU Business School and the 2015 European Fencing Championships; Clarens,
Glion and Caux, which say `P131 Montreux` too, are left to their own features. Lausanne
keeps the Treaty of Lausanne, the 2020 Winter Youth Olympics and Eurovision 1989; Geneva,
the international organisations seated there. `/within` over Montreux with `wrangler dev`
reads the town's article, then the festival's and the two others', then the railway
stations, which is what prominence ranks next.

**What it does not find.** An item that says where it is only by its coordinates (P625)
and names no place -- a battle, a demolished building, an archaeological site. Finding
those is a question about an area, not about an item, and wants a spatial index beside the
archive; Wikipedia's `geo_tags` dumps would find mostly the same items.

