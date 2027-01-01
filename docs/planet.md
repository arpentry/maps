# The planet on one machine

The archives of the world -- the map's tiles, the gazetteer it is searched through, the
Wikidata items its places link to and the roads a route is asked of -- built on one large
server by the scripts in `scripts/planet`, with the commands a laptop builds Switzerland's
with. One Debian machine with the memory the derive asks for and the disk the inputs fill.
What each stage takes is written down as it runs.

| Script | Runs on | Does |
| --- | --- | --- |
| `push.sh` | the laptop | copies this tree to the server, as git would commit it |
| `setup.sh` | the server | installs what the build needs and prepares where it lives |
| `run.sh` | the server | downloads the inputs and builds the archives, resuming where it stopped |
| `upload.sh` | the server | puts the archives in the bucket the Workers read |
| `clean.sh` | the server | removes everything the others put there |

## What it takes

The inputs, as of 2026-11-13:

| Input | Size | From |
| --- | --- | --- |
| the planet, `planet-261109.osm.pbf` | 95.8 GB | planet.openstreetmap.org, checked against its md5 |
| Mapterhorn's `planet.pmtiles`, zooms 0 to 12 | 355.6 GB | download.mapterhorn.com, checked against the md5 its list publishes |
| GEBCO_2026, the netCDF grid | 4.3 GB zipped, 7 GB unzipped | dap.ceda.ac.uk |
| the water polygons, split, in Web Mercator | 0.93 GB and 0.02 GB zipped | osmdata.openstreetmap.de |
| the Antarctic ice sheet polygons, split, in Web Mercator | 0.05 GB zipped | osmdata.openstreetmap.de |
| Overture's themes, release 2026-10-21.0, for the Overture flavor alone | 596 GB in 987 files: the buildings 277 GB, the land cover 109 GB | Overture's bucket on S3 |
| Wikidata's items, `wikidata-20261109-all.json.gz` | 157.0 GB | dumps.wikimedia.org, checked against its md5 |
| Commons' structured data, `commons-20261109-mediainfo.json.gz` | 80.4 GB | the same |
| Commons' categories, `commonswiki-20261001-categorylinks.sql.gz` and `-linktarget.sql.gz` | 12.6 GB and 2.2 GB | the same |

Overture's themes are downloaded as it publishes them, GeoParquet files in a directory per
type, forty-eight connections at a time, and read by the import as they are
(`arpentry-geoparquet`, on the Arrow project's `parquet` crate): no other program stands
between the bucket and the collections. The land cover is one of the types. Overture
publishes it in bands of detail mixed in the same 128 files, and the map draws only the band
for the small scales, 26,293 polygons of 123 million. That band lies in nearly every row
group (106 of the first file's 128), the files carry no page index and the geometries are 96%
of their bytes, so no reader could skip to it: all 109 GB are fetched and imported with the
rest, each feature with the zooms it was made for, and the `landcover` recipe keeps the band.

No one publishes the sea floor as Terrarium tiles, so `run.sh` builds them from GEBCO's grid
as the Java basemap's README does: `gdalwarp` to Web Mercator at zoom 8's resolution,
`rio rgbify` into a pyramid, `pmtiles convert`. That writes about 10 GB three times over.

The four Wikimedia dumps are what the items are read from (`docs/wikidata.md` §5), and no
other stage reads them. Wikimedia lists the runs and their checksums, and `run.sh` takes the
newest run that holds each file, but downloads it from a mirror, `dumps.wikimedia.your.org`:
Wikimedia allows a client three connections and throttles each to a few MB/s, more than half
a day for these 252 GB. They go to `inputs/wikimedia`, and a link there to another disk keeps
them apart from the build and keeps them after a clean, for the next build to reuse until
Wikimedia publishes new ones.

What the first build took, from 14 to 16 November 2026, on 64 cores with 503 GB of memory
and NVMe disks, from its `logs/measures.tsv`. Peak resident memory counts the pages of the
collections a program maps, so it says more than what was allocated: the 512 GB swap file
saw under 1 GB.

| Stage | Wall | Peak resident | What it wrote |
| --- | --- | --- | --- |
| the planet's download | 17 min | | 95.8 GB, at the link's 95 MB/s |
| Mapterhorn's download | 62 min | | 355.6 GB |
| `gebco` | 5 min | 25.5 GB | 10.2 GB of Terrarium tiles to zoom 8 |
| `relief`, the sea floor | 15 s | 1.1 GB | 184 MB |
| `relief`, the land | 52 min | 3.0 GB | 28.7 GB, the one stage that kept every core busy |
| `import` | 1 h 48 | 368 GB | 299 M points, 353 M lines, 862 M areas |
| `derive` | 3 h 04 | 497 GB | the 100 collections the map reads |
| `export` | 17 h 30 | 419 GB | 356,785,493 tiles, 219 GB, verified in 22 s |
| `search` | 47 min | 326 GB | 69,287,697 entries in 9,978 shards, 4.1 GB |
| `items` | 50 min | 11.1 GB | 220 MB |

The map has changed since: its zoom 14 carries what the deeper zooms draw, the small scales
draw Overture's land cover, and names come in 25 languages, so the next export is not this
one's. Nor is the next relief: the land was traced to zoom 12 here, the depth of Mapterhorn's
planet, and is now traced to zoom 14, with contours two to ten times closer from zoom 11 on.
A production tile of zoom 14 held contours 200 m apart, stretched from zoom 12; traced at its
own zoom it holds them 20 m apart. Each level traced has four times the tiles of the one
above, so expect the land's relief to take hours where it took 52 minutes and to write some
hundreds of GB where it wrote 28.7: on a corner of the Alps, a level past the elevation's
depth took 3.6 times as long and 3.5 times the bytes as the level before it, and the next
twice. Neither figure has been measured on the planet. The `routing` stage has not run on the planet at all; see *Building* below.

**Disk.** The build's directory held about 1.8 TB when it was done: the inputs, 500 GB
without Wikimedia's; the collections and the relief, 530 GB; the archives, 223 GB; and the
swap file, 550 GB. While it runs it holds more: the import's node locations, 160 GB of
scratch deleted when it ends, and the archive the writer stages beside itself before writing
it whole, so twice its size. `setup.sh` warns below 3 TB free. Either 7 TB disk holds it
alone.

**Memory.** The derive runs every recipe whose inputs are ready at once, and a chain level
holds all of its inputs (`docs/pipeline.md` §8). `--swap` puts a swap file on the disks as a
backstop, so that a derive that outgrows memory slows down rather than being killed after
hours; with 503 GB it was not needed. The import's node locations are mapped files, read
through the page cache, and need no swap.

## Building

From the laptop, copy the tree:

```sh
scripts/planet/push.sh debian@server
```

On the server, look at the disks first:

```sh
lsblk -o NAME,SIZE,TYPE,FSTYPE,MOUNTPOINTS
```

Where the system is installed across both disks as a mirror (`md` devices of type `raid1`
under both, as rented servers often come), build in a directory of the filesystem they
carry, `/srv/arpentry` by default. Where both are blank, `--raid` erases them and stripes
them into one XFS filesystem mounted there: 14 TB at twice the bandwidth, and no redundancy,
which a build that can be run again does not need. It refuses a disk that holds anything,
and asks before it begins. Where each disk is mounted on its own, give `--root` a directory
on one of them: either holds the build.

```sh
cd arpentry-maps
scripts/planet/setup.sh --swap 512G                                  # on the mirror
scripts/planet/setup.sh --raid /dev/nvme0n1 /dev/nvme1n1 --swap 512G # or on two blank disks
scripts/planet/setup.sh --root /srv/data1/arpentry --swap 512G       # or on one of two mounted
```

Run it as the user who will run the build; it asks sudo for what needs root. It writes down
each change outside the build's directory in `/var/lib/arpentry-planet` as it makes it, so a
setup that stops halfway is still undone in full, and running it again finishes it, a swap
file cut off while it was written included. Neither the array nor the swap is written into
`/etc/fstab`, so after a reboot, `setup.sh` again mounts the one and turns on the other.

Then build:

```sh
scripts/planet/run.sh                        # starts it, and follows its log
scripts/planet/run.sh                        # while it runs: follows it again
scripts/planet/run.sh --stop                 # stops it
tail -f /srv/arpentry/logs/derive.log        # or follow one stage
```

The build runs in the background, in a session of its own under nohup, so neither a closed
ssh connection nor a Ctrl-C reaches it. The command that starts it, or finds it running,
follows its log, `logs/run.log`, until it ends; Ctrl-C stops the following and the build goes
on. `run.sh --stop` is the one way to stop it, and it stops every program the build started.

The stages, in the order they run, and what each leaves in `/srv/arpentry/out`:

| Stage | Does | Writes |
| --- | --- | --- |
| `build` | compiles the two programs from this tree | |
| `fetch` | downloads the inputs above | |
| `gebco` | encodes GEBCO's grid as Terrarium tiles | |
| `relief` | traces the sea floor, and the land to zoom 14, the deepest zoom written | |
| `import` | reads the water, the ice and the planet into collections or, when `ARPENTRY_FLAVOR` is `overture`, Overture's themes in place of the planet, its land cover among them, with the canopy files in `inputs/canopy`, of which there are none unless `scripts/canopy.sh` fetched some | |
| `derive` | builds the collections the map's tiles read | |
| `export` | renders zooms 0 to 14, and checks the archive with `pmtiles verify` | `planet.pmtiles` |
| `search` | builds the places, reads the landmarks out of Wikidata's dump and indexes them (`docs/search.md` §5) | `planet.gazetteer` |
| `items` | reads the items the places link to out of Wikimedia's dumps (`docs/wikidata.md`) | `planet.items` |
| `routing` | imports, orders and contracts the roads, for a car (`docs/routing.md`) | `routing/car.routing` |

`run.sh relief` runs one. Each step leaves a mark in `/srv/arpentry/state` when it succeeds
and is skipped when its mark is there, so after a failure, a crash or a reboot the same
command starts again at the step that stopped. That step starts over, except that a
download resumes where it was and the derive keeps the collections it finished. A file put
where a download goes before the run is used as it is: a `gebco.pmtiles` already built, in
`/srv/arpentry/inputs/gebco`, skips GEBCO altogether.

The Swiss archive is written to zoom 16, the deepest the map draws anything new at; the
planet's stops at 14, where an archive stays a size one can store, and the Worker cuts every
deeper zoom out of its zoom 14 tiles. So those are exported in `--mode custom`: they carry
what the map draws through zoom 16, the icons of the points of interest, the house numbers,
the one-way arrows and the heights the buildings stand to. An archive exported to 14 without
it has none of them, at any zoom.

The routing stage reads the planet's file itself, not the collections, and lays the roads
on Mapterhorn's elevation. It is the one stage that has not run at this scale: the largest
graph built so far is Germany's, by estimate a sixteenth of the planet's, in under half an
hour and 26 GB of memory (`docs/routing.md` §12). Scaled from it, the three archives would
be some 26, 52 and 60 GB, and the program holds each whole while it writes it. Since
2026-11-24 the stage builds the car's alone (`--profiles car`): the routes Worker serves no
other, a bike's and a walker's archive each being larger than the car's to keep in the
bucket. Once the archive is written, 20 routes of its hierarchy and 20 of the archive are
compared with Dijkstra's algorithm on the graph, and an archive that disagrees fails the
stage. The archive is written beside `out/routing` and moved there, so what is there is
whole, and one build's. The stage runs last, so whatever it does, the map, the gazetteer and
the items are built by then.

`logs/measures.tsv` holds each program's wall time, CPU time and peak resident memory.
[docs/planet-next.md](planet-next.md) has what the first build measured, and what to change
before the next one.

### The Overture flavor

```sh
ARPENTRY_FLAVOR=overture scripts/planet/run.sh
```

builds the map drawn from what Overture Maps publishes (`crates/arpentry-basemap/map/flavor.js`),
beside the other. The recipes write both flavors' collections under the same names, so the
Overture flavor has a directory of its own, `/srv/arpentry/overture`, with its `data`, its
`out/planet.pmtiles` and the marks of its import, derive and export. The downloads and the
relief are the same for both and are there once: the relief is traced into
`/srv/arpentry/relief` and linked from each flavor's `data`, and a flavor fetches only what
it is built from, so this one does not take the planet. Its stages are the same ten: its
gazetteer is built from Overture's own places, divisions, streets and addresses
(`docs/search.md` §9), 450 million addresses among them, and its routing from Overture's
segments (`docs/routing.md` §13), which no other type is read for. One build runs at a time,
whichever the flavor, beside the relief when it is traced as a job of its own (`run.sh
relief`), and `upload.sh` under the same variable names the archives `planet-overture`,
which are the ones `arpentry.com` reads: it is drawn from this flavor alone (the root
README's *Apps*).

What its first build took, on 21 and 22 November 2026, on the same server, from release
2026-10-21.0:

| Stage | Wall | Peak resident | What it wrote |
| --- | --- | --- | --- |
| the themes' download | 73 min, and 20 for the land cover | | 596 GB in 987 files |
| `import` | 31 min | 390 GB | 709 M points, 453 M lines, 2,803 M areas |
| `derive` | 7 h 05 | not measured | 124 collections: `tagged.areas` 359 GB, `building` 361 GB |
| `export` | 8 h 55 | 493 GB | 356,785,493 tiles, 297 GB, verified in 23 s |

With the land cover drawn at every zoom (`map/layers/landcover`), built on 23 November: the
five levels of its detailed band took 2 h 25 a tile at a time and never held more than 7 GB,
100 million polygons at zoom 12 down to 2 million at zoom 8, and the export 9 h 16 for an
archive of 400 GB, 103 GB more than without it.

The derive's own memory peaked near 413 GB with 72 GB more in swap, while the roads' first
level was built; `measures.tsv` gives it a figure larger than the machine, which is not one.
Two hours of it went to writing the features of `tagged.areas` and of `building` once they
were sorted, an hour each, which is the first thing to shorten. The import was six hours
before a collection's features were encoded on every core
(`crates/arpentry-collection/src/writer.rs`).

### Building again

`run.sh --from <stage>` forgets the marks of a stage and of every stage built from its
work, so that they run again:

| `--from` | Runs again |
| --- | --- |
| `build` or `fetch` | everything |
| `gebco` | `gebco`, `relief`, `export` |
| `relief` | `relief`, `export` |
| `import` | `import`, `derive`, `export`, `search`, `items` |
| `derive` | `derive`, `export`, `search`, `items` |
| `search` | `search`, `items` |
| `routing` | `routing` |

The relief and the collections are made apart and meet in the export, and the routing reads
only what was downloaded, so a change to the map never rebuilds the roads.

"Everything" keeps the downloads, since a file that is there is not fetched again. So on a
server that still holds the last build, a tree that changed the programs and the map is
built with three commands, which download only what the new tree reads and the old one did
not:

```sh
scripts/planet/push.sh debian@server         # from the laptop
scripts/planet/setup.sh                      # on the server: what the new tree needs installed
scripts/planet/run.sh --from fetch
```

To build from newer data, remove the link the download is known by before that:
`inputs/osm/planet.osm.pbf` for the planet of the week, and the four links in
`inputs/wikimedia` for Wikimedia's newest run. The files they pointed to stay until they are
deleted. A newer release of Overture is a change to `OVERTURE_RELEASE` in `run.sh`.

## Publishing

`upload.sh` puts the archives in the bucket, from the server, which has them and a fast
link: the first build's tiles went up in 51 minutes. It hands each to `scripts/upload.sh`,
which reads the bucket from the Workers' `wrangler.toml`, this tree's or those of the
directory `ARPENTRY_APPS` names, and sends the file in parts over R2's S3 API. That takes
an R2 API token, made as the header of `scripts/upload.sh` says, and the account's id,
since the server has no wrangler to read it with. They are read from the environment the
command is started in and written nowhere:

```sh
scripts/planet/upload.sh --dry-run           # says what would go where, and stops
R2_ACCESS_KEY_ID=... R2_SECRET_ACCESS_KEY=... CLOUDFLARE_ACCOUNT_ID=... \
    scripts/planet/upload.sh                 # every archive that is built
scripts/planet/upload.sh                     # while it runs: follows it again
scripts/planet/upload.sh --stop              # stops it
```

It says what it will send where and asks before it sends anything. The upload then runs as
the build does, in the background, with its log in `logs/upload.log`. An archive goes up
only once the stage that writes it is done, so the upload may start while the build is at a
later stage -- the tiles go up while the roads are built -- and `upload.sh tiles` sends one.
An archive the bucket already holds as it is here is not sent again, so after a failure, or
once a later stage has finished, the same command sends the rest. An upload stopped midway
leaves no object, only parts, which R2 drops after a week unless the bucket's lifecycle
rules say otherwise.

The archives go under the keys of a build named after its flavor: `planet-overture` for
Overture's, which is the one `arpentry.com` reads, and `planet` for OpenStreetMap's, which
nothing deployed reads. The `wrangler.toml` of this tree name a build called `map`: pass
`--name map`, or name the planet's keys there.

| Archive | Key | Read by | Named in its `wrangler.toml` by |
| --- | --- | --- | --- |
| `planet.items` | `planet-overture.items` | `apps/places` | `ITEMS_KEY` |
| `planet.gazetteer` | `planet-overture.gazetteer` | `apps/places` | `SEARCH_KEY` |
| `planet.pmtiles` | `planet-overture.pmtiles` | `apps/tiles` | `ARCHIVE_KEY` |
| `routing/car.routing` | `planet-overture.routing` | `apps/routes` | `ROUTING_KEY` |

`scripts/upload.sh` refuses a routing archive that is not a car's: the Worker has no key
for another.

They go up in that order: the items before the gazetteer whose cards show them, and the
small before the large, so that a token R2 refuses is known in seconds.

**What changes when.** Each object has a generation of its own, its tag, which every URL
of the Worker that reads it carries. Where a Worker's `wrangler.toml` names the key an
archive goes under, the Worker serves the archive as soon as it is whole: `upload.sh` says
`live`. Where it names another, the archive waits in the bucket beside the one being
served, until that line names it and the Worker is deployed:
`upload.sh` says `staged`.

The style is not in the archive. It is the tiles Worker's, built from this tree's map when
the Worker is deployed. So when the map's style changed with its tiles, an archive
uploaded over the one being served is drawn by the old style until the new one is
deployed, and a deploy made first has the new style draw the old tiles. To change both at
once, give the build a name of its own:

```sh
scripts/planet/upload.sh --name planet-2
```

The archives then go under `planet-2.pmtiles`, `planet-2.gazetteer`, `planet-2.items` and
`planet-2.routing`, and nothing that is served changes. The commit that
names them in `ARCHIVE_KEY`, `SEARCH_KEY` and `ITEMS_KEY` changes the tiles, the style and
the search together when it is deployed, and reverting it goes back. The objects of the
build before stay in the bucket until they are deleted there.

**The roads.** The routes Worker reads one routing archive, the car's, at
`planet-overture.routing`. Until 2026-11-24 it read three, `planet-7.{car,bike,foot}.routing`:
the planet's routing archives in
version 7 of their format, built on 2026-11-18 by `run.sh --from routing` in 4 h 08 and
256 GB, of 63, 91 and 103 GB. An opened one holds 9 MiB: version 6's directory named every
leaf and every snap tile and was read whole, 84 to 103 MiB deflated and over 300 MiB
decoded, more than an isolate has, and version 7 keeps what does not grow with the graph
and reads the rest in parts (`docs/routing.md` §12, *Version 7*). A route is answered on
every road network of 200 junctions or more, 1,564 of them by car, and none between two:
the graph has no ferries. The reader reads no archive of another version, and the key no
longer names one, so an archive of a new version is not uploaded over the one being
served: it goes up under a name of its own (`upload.sh --name`), before the commit that
names it in `ROUTING_KEY` is deployed.

## Cleaning up

Once the archives are uploaded:

```sh
scripts/planet/clean.sh
```

It says what it will remove and asks. It removes what `setup.sh` wrote down and nothing
else: the swap file; `/srv/arpentry`, with the inputs, the collections, the toolchain and the
archives; the array, leaving its two disks blank, as setup found them; the packages installed
since setup first ran, unless removing them would take something installed before with them;
the tree, unless `--keep-tree`; and the record. Nothing is left in the home directory
besides the tree: Rust, cargo's cache, the Python environment and the temporary files all
live under `/srv/arpentry`. Wikimedia's dumps stay where `inputs/wikimedia` linked to, if it
was a link to another disk.
