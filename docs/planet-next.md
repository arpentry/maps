# The next planet build

What the first build of the planet on one machine measured, and what to change before the
next one, the largest gain first. It ran on 14 and 15 November 2026 with `scripts/planet`
(`docs/planet.md`), on a Debian 13 server with 64 cores, 503 GB of memory and NVMe disks.
The numbers are that run's `logs/measures.tsv`; "cores" is CPU time over wall time, the
cores a stage kept busy on average. They also stand in for the extrapolations of
`docs/distributed.md` §2.

**Most of it is carried out.** The planet has been built again since, from Overture Maps, with
the changes marked done below; `docs/planet.md` has what that build took. What each section
says of the code is the code of the first build, and the reasons are kept because the
measurements are.

| | Change | Now |
| --- | --- | --- |
| 1 | The export's two shared caches | done, 15 and 16 November; their share of the gain was not measured apart |
| 2 | The chains' first level | done for the most part by 3: what it measured was waiting. The land cover's chain is built a tile at a time (`piecewise`) |
| 3 | The derive's recipes wait on one another | done, 16 November |
| 4 | The import finishes on one core | done, 16 November |
| 5 | Stages that could overlap | not done |
| 6 | The export says nothing until it ends | not done |
| 7 | Search for the planet | done: the `search`, `items` and `routing` stages |
| 8 | Right-to-left names on the page | done, 16 November: MapLibre 6.17 joins and orders them itself |

## What it took

| Stage | Wall | CPU | Cores | Peak resident | What it wrote |
| --- | --- | --- | --- | --- | --- |
| Planet download | 17 min | | | | 95.8 GB at 96 MB/s |
| Mapterhorn download | 62 min | | | | 355.6 GB at 95 MB/s |
| GEBCO: download, warp, encode, convert | 6 min | 4.5 core-hours | | 25.5 GB | 10.2 GB of Terrarium tiles to zoom 8 |
| Sea-floor relief | 15 s | 14 core-min | 57 | 1.1 GB | 87,381 tiles, 184 MB |
| Land relief | 52 min | 54.6 core-hours | 62 | 3.0 GB | 22,369,621 tiles, 28.7 GB |
| Import | 1 h 48 | 15.8 core-hours | 9 | 368 GB | 299 M points, 353 M lines, 862 M areas |
| Derive, the map's collections | 3 h 04 | 32.9 core-hours | 11 | 497 GB | 100 collections |
| Export, zooms 0 to 14 | 17 h 30 | 428 core-hours | 24 | 419 GB | 356,785,493 tiles: 257 GB rendered, 219 GB stored |

The stages ran for 24 h 40 in all. The build took from 00:37 on 14 November to 19:46 on 15
November; the rest went to the stops this document's last section lists. The archive
stores each distinct tile once, 95 million contents for 357 million tiles, most of the
others open sea, and `pmtiles verify` passed in 22 s.

Peak resident memory counts the mapped collections' pages, so it overstates what was
allocated: the derive's own allocations were about 43 GB, and the 512 GB swap file saw
under 1 GB. Both downloads ran at the same 95 MB/s from different hosts, so that is the
server's link.

The relief is the one stage that kept every core busy. The others kept 9 to 24 of the 64
busy, and that is where the next build can gain the most.

## What to change, as written after the first build

### 1. The export keeps 24 of the 64 cores busy

The export used 428 core-hours in 17 h 30, 24 cores of 64 on average, and its time did not
follow its data. From Antarctica to western China, mostly ice, sea and desert, 56% to 80%
along zoom 14 took 2 h 30; the last fifth, the densest of all (eastern China, India,
Africa's north, Europe east of Greenwich), took about 3 hours. Sampled at zoom 14 after
10 h 40: the machine 77% idle, 12 to 14 of the export's 66 threads running and the rest
asleep, no I/O wait, ten major page faults in twenty seconds, and 80,000 context switches a
second. Threads that sleep and wake that often are queueing for a lock, and the cheaper a
tile is to draw, the larger the share of its time the lock takes.

It is not the in-order writing: `write` in `crates/arpentry-pipeline/src/export.rs` drains
every rendered tile into `early` as it arrives, so a renderer never waits for the writer.
Two caches every tile at zoom 13 and 14 goes through, each behind one lock for all threads,
are the suspects:

- `Ancestors` in `crates/arpentry-pipeline/src/overzoom.rs`, an `RwLock` over the decoded
  relief tiles a stretched tile is cut from. Every stretched tile reads it; every cold
  ancestor writes it, which stalls the readers.
- The leaf-directory cache in `crates/arpentry-pmtiles/src/archive.rs`, a `Mutex` taken for
  every tile read from the terrain and bathymetry archives.

Confirm before changing either: profile the export (`perf` needs root on Debian), or
export one dense area at zoom 14 with `RAYON_NUM_THREADS` at 8, 16, 32 and 64 and see where
it stops scaling. The likely fix is a cache each thread keeps for itself, as a join's
`Regions` is (`crates/arpentry-pipeline/src/region.rs`), or one sharded by tile. At the relief's 62
cores, the export would take less than half as long.

*Done.* A thread looks first at the ancestors it used last, which no lock guards,
and finding a leaf directory is a read. Neither was measured on the planet apart
from the rest. The next export, of Overture's map, wrote as many tiles in 8 h 55
(`docs/planet.md`).

### 2. The derive's time is the chains' first level

The derive ran 3 h 04 on 11 cores on average. Its slowest recipes, from its own summary:

| Recipe | Time | Features |
| --- | --- | --- |
| `amenity.z12` | 2 h 55 | 965 k |
| `leisure.z12` | 2 h 45 | 1.1 M |
| `landuse.z12` | 2 h 24 | 14.6 M |
| `waterway.z12` | 2 h 05 | 22.3 M |
| `railway.z12` | 2 h 03 | 146 k |
| `natural.z12` | 1 h 23 | 19.5 M |
| `highway.z12` | 54 min | 72.3 M |

The zoom 12 levels started together and ran on a few cores each. `amenity.z12` is the
critical path, and the time does not follow the features: under a million amenity areas
took longer than 72 million highways, and 146 thousand railways two hours. That is the
"giant components" of `docs/distributed.md` §14: a chain level merges what overlaps, and
across the planet a few components hold most of the members, each merged on one thread.

Measure the components of `amenity.z12` and `railway.z12` first: how many there are and how
large the largest are. Then either move the chains to the `group` shape of
`docs/distributed.md` §7, which merges components in parallel, or split a large component's
union into the tree of Hilbert-sorted chunks §14 describes.

*What it was.* Over Switzerland the same levels reported 18 s in a full derive and 0.3 s or less
forced alone: the times above were mostly waiting for the threads another recipe held, which is
the next section.

### 3. The derive's recipes wait on one another

The first derive attempt ran 4.5 hours and published nothing: every recipe's producer is a
`par_iter` on rayon's one pool, started from a thread outside it, and the pool's workers
take local and stolen work before injected work. So the most expensive recipe, then the
gazetteer's `places.line`, held all 64 workers, while `ocean` and `ocean.simplified`, whole
in their staging files, waited hours for their final sort. Two more things keep cores idle
in `crates/arpentry-pipeline/src/derive.rs`:

- A producer blocks inside the pool on its recipe's `sync_channel` when that recipe's one
  writer thread falls behind, and a blocked worker runs nothing else.
- `CollectionWriter::finish` sorts in parallel, but packs the index, writes the
  identifiers and copies every record into storage order on one thread: the derive sat at
  a load of 7 while collections finished.

The runs of `docs/distributed.md` §6 answer the last two: each worker writes a sorted run,
and `assemble` merges them. For fairness, give each recipe a share of the pool rather than
the whole of it.

*Done otherwise.* Each recipe runs on a pool of its own, as wide as the machine, and the system
shares the cores among them. A collection is finished on every core, with no runs
to merge.

### 4. The import finishes on one core

The import read the nodes in 8 minutes, the ways in 28 and the relations in 21, then spent
52 minutes on one core finishing `osm.points`, `osm.lines` and `osm.areas`: the same
`finish`. Finishing the three at once, or each from runs, would save most of that hour.

*Done* by finishing each on every core. The three are still finished one after
another.

### 5. Stages that could overlap

`run.sh` runs its stages one after another, and some do not depend on each other. The
link was the limit for the downloads, so downloading two files at once gains nothing, but
the import needs only the planet, and the land relief only Mapterhorn:

```text
planet download ─▶ import ─▶ derive ─▶ export
Mapterhorn download ─▶ land relief ─┘
GEBCO ─▶ sea-floor relief ──────────┘
```

The import keeps 9 cores busy for most of its 1 h 48, while the Mapterhorn download (62 min)
and then the land relief (52 min) run beside it. That saves about an hour and a half. It
makes `run.sh`'s stages a small graph rather than a list.

*Not done*: the stages are a list, though the relief can be traced beside a build
(`run.sh relief`).

### 6. The export says nothing until it ends

The tracer reports its progress; the export prints one line when it is done. Its position
was found by decoding the last tile in its staging file and reading the place names in it
(Greenland at 11%, southern Brazil at 47%), and an estimate drawn from how much data each
region holds came out 8 hours too late, because time did not follow the data. An export
that prints its zoom, the tiles done out of the zoom's total, and its rate, once a minute,
would give the estimate directly.

*Not done.*

### 7. Search for the planet

The gazetteer's recipes were left out of this build: before the indexed lookup, `places.line`
alone held the machine for hours. With it (Switzerland's `places.*` from 61 s to
7 s, byte for byte), `derive <map> <data> places` and then `arpentry index` can be measured
on the planet, as a stage of their own after the map's derive.

*Done*, and followed by stages for the items and the roads.

### 8. Smaller things

- **Swap.** 503 GB was enough; writing 512 GB of swap took minutes for less than 1 GB used.
  Keep `--swap` for a machine with less memory.
- **The second disk.** Everything ran on `/srv/data1`. The build was bound by CPU, with no
  I/O wait anywhere, so splitting it across the two disks would gain nothing.
- **Before publishing.** The glyphs in `crates/arpentry-basemap/map/assets` cover Latin,
  Greek and Cyrillic. MapLibre draws the rest with the browser's fonts, and since 6.9 it joins
  Arabic and orders right-to-left text itself, which the page needed a plugin for when this was
  written. `scripts/upload.sh` sends 64 MiB parts, and rclone larger ones by itself
  for a file that would need more than R2's 10,000.

## Fixed during the first build

What went wrong and is fixed, so that the next build does not find it again:

- The rio-rgbify patch did not reach the code that ran: the patched file kept its size and,
  within the second pip wrote it, its time, so Python ran the bytecode compiled before it.
  `setup.sh` deletes that bytecode and checks what runs.
- `pmtiles convert` looked up each of GEBCO's 87,381 tiles by scanning a 10 GB table that
  rio-rgbify writes without an index: 40 minutes, now 30 seconds.
- Two runs were lost to a Ctrl-C in tmux. The build now runs in a session of its own, under
  nohup, which neither a Ctrl-C nor a closed connection reaches, and `run.sh --stop` is the
  way to stop it.
- `tr` and mawk held the logs in blocks, so a quiet stage showed nothing for hours.
- A killed writer leaves its unfinished collection behind; `run.sh` removes those before
  the import and the derive.
- `swapon` is not on a user's PATH on Debian; the scripts read `/proc/swaps`.
- The derive builds only the collections the map's tileset reads.
