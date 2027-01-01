# Circuits

An investigation and a prototype, written 2026-10-09. It asks whether the Chinese postman
problem -- the shortest closed walk that covers every road of a region -- can be answered in
this tree over our own roads, in a Worker, the way routes and tours are (`docs/routing.md`,
`docs/tours.md`). It can. The solver is `crates/arpentry-postman`. `Router::area` in
`crates/arpentry-routing` reads the roads it covers. `GET /{generation}/{profile}/circuit` on
the routes Worker joins the two.
Numbers come from a 10-core laptop over the Swiss archives; none has been measured deployed.
The solver and the command line take a car, a bike or a walker; the Worker, and so the page,
serve the car alone.

## 1. The question

A reader draws a region on the map and asks for a walk that covers every road in it and
comes back where it started, as a postman, a street sweeper or a camera car would. Three
choices are theirs:

- **the region**, a polygon, asked as `?geometry=` in GeoJSON;
- **the variant**, how each road is covered (§2);
- **the classes of road** covered: a car's circuit without motorways, a walker's without
  footpaths. An excluded class is neither covered nor walked on to get between the roads
  that are.

The network is directed: a road may be travelled from its tail to its head, from its head to
its tail, or both, as the profile's one-way rules say (`profile.rs`). A road open both ways
is two arcs.

## 2. Two variants, and the one left out

- **Directed**: every arc is covered. A two-way road is walked twice, once each way; a
  one-way road once, the way it goes. This is the directed Chinese postman problem, which is
  exact in polynomial time: a minimum-cost flow, then an Euler circuit.
- **Undirected**: every road once, in either direction, one-way or not. A car's circuit may
  then drive against a one-way street; the answer says how many times (`against`). This is
  the undirected problem: a minimum-weight perfect matching of the junctions with an odd
  number of road ends, then an Euler circuit.

**The mixed problem** -- one-way roads one way, two-way roads once in either direction --
is what a car covering every street would want. It is NP-hard, and neither variant pretends
to solve it.

A consequence of the directed model decides most of its answers. A two-way road adds an arc
in and an arc out at each of its ends, so it never unbalances a junction: **only one-way
roads do**. On foot nothing is one-way, every junction is balanced already, and a directed
circuit walks every street twice with nothing between (§6). Directed is what covers both
sides of every street; undirected, every street once.

## 3. The roads of a region

**Road classes.** The import reduced `highway` to speeds and dropped it. Format version 5 of
the routing archive keeps a class per edge, in eight groups (`Class` in `profile.rs`):
motorway, main (trunk, primary), secondary (secondary, tertiary), local (residential,
unclassified, living street, road), service, track, cycleway, and path (footway, path,
pedestrian, bridleway, steps). `Profile::classes` is read off the speeds themselves, so the
classes a profile offers cannot disagree with the ways it takes: a car offers the first five,
a bike and a walker every one but motorways.

**Snap tiles are an area index.** Each z14 tile already held every edge a route may start
on, within 100 m of the tile: its ends, its weight each way and its shape. Version 5 adds the
edge's class and its number in the graph, so that an edge in several tiles is read once.
`Router::area(bounds)` reads the tiles that meet a rectangle in one round, and answers each
edge whose shape passes through it. Since version 7 the round comes after one for the pages
that say where those tiles are, when they are not at hand (`docs/routing.md` §12). The archives grow by 2.5 to 3.9% (car 199 to 207 MB).
Tiles hold only the profile's strongly connected networks, the largest and since
2026-11-18 every other of 200 junctions or more (`docs/routing.md` §12): a closed walk
stays on one of them.

**Which roads are covered.** The region's bounds grown by 1 km on every side (`MARGIN`) are
read. Every road of a selected class there may be walked on; the roads whose middle, half way
along their length, lies inside the polygon are the ones covered. Two regions side by side
cover no road twice.

## 4. The solver

`crates/arpentry-postman`, single-threaded, reading no clock, building for wasm. Each step a
module:

1. **Reach** (`reach.rs`). A closed walk stays within one strongly connected component of
   the arcs it may use. Cut out of a larger network, a region has a few roads it cannot come
   back from -- a one-way street whose way back leaves the margin, a path joined only by a
   class left out. The circuit covers the component with the most required road, and says
   how many it left out (`left_out`), a value and not an error.
2. **Connect** (`solve.rs`). The roads a polygon covers often fall apart, joined only by
   roads half outside it. Their groups are joined by a spanning tree of the shortest paths
   between them, the usual heuristic for the rural postman. Where they all meet, nothing is
   added and the circuit is exact (directed); where they do not, it is a heuristic.
3. **Balance, directed** (`flow.rs`). Each junction's surplus of arrivals over departures is
   walked off to a deficit by the cheapest paths: a minimum-cost flow by successive shortest
   paths, Dijkstra over the residual network with potentials. Each search stops at the sink,
   and what every node gains is kept once rather than added to each, so a search costs what
   it touches: 4.4 s fell to 0.6 s on a 10 km square by car.
4. **Parity, undirected** (`matching.rs`). The odd junctions are matched in pairs walked
   between. An exact matching (Edmonds' blossoms) over thousands of junctions is too slow, so
   each is offered its 16 nearest, matched cheapest first, and the pairs are improved two by
   two: (a, b) and (c, d) become (a, c) and (b, d) where that costs less. The distance from
   b to d is searched only as far as would make the exchange worth it, and after the first
   pass only junctions whose mates changed are looked at again.
5. **Order** (`euler.rs`). Any Euler circuit costs the same, but Hierholzer's turns at
   random, and a circuit that U-turns at every junction cannot be followed. Each junction's
   arrivals are paired with its departures by the smallest turn, which splits the walk into
   cycles; cycles meeting at a junction are joined by exchanging two pairs, the exchange that
   adds the least turning first. A U-turn is left where a road ends and where an exchange
   needs one. Undirected, the whole circuit is then taken whichever way round is faster:
   uphill one way is downhill the other.

**The bound.** Whatever else it walks, a circuit has to balance the required roads alone,
so the least that costs is a lower bound on any circuit's walking between them (`bound` in
the answer). Directed, it is the flow over the required roads alone, and where they all meet
it is exactly what the circuit walks. Undirected, it is half the sum of each odd junction's
distance to the nearest other, timed at the mean of each road's two directions: a weak bound,
about half the best matching.

**How good is the matching.** Against an exact matching (networkx's blossoms) on Lausanne by
car: over 302 odd junctions, a square kilometre, the heuristic was 2.4% above the best; over
3,128, nine square kilometres, 5.2% above the best restricted to each junction's 48 nearest.
The first version, offered 8 nearest and improving only pairs whose distances it already
knew, was 22% above. On random graphs small enough to try every matching it is 0.6% above.

Every answer is checked from scratch in the tests: a closed, contiguous walk, every arc walked
its way (directed), every required road covered exactly once the variant's way, and the bound
below what is walked. The flow's potentials certify it optimal: no residual arc costs less
than nothing.

## 5. The Worker and the page

`GET /{generation}/{profile}/circuit?geometry=…&variant=…&classes=…&start=…` on
`routes.arpentry.com`. `geometry` is a GeoJSON `Polygon` or `MultiPolygon` (or a `Feature`
of one) in degrees, holes honoured; `variant` is `directed` (the default) or `undirected`;
`classes` the class names separated by commas, by default every one the profile offers;
`start` a `lon,lat` the circuit starts nearest. `/routes.json` names the endpoint and each
profile's `classes`, for the one profile served, the car's.

The answer is a GeoJSON `Feature`: one closed `LineString`, heights as a third coordinate,
and properties in milliseconds and metres -- the `variant`; `time`, `distance`, `ascent`,
`descent`; `roads`, how many it covers; `service` and `deadhead`, the time and distance covering roads
and walking between them, with the `ranges` of positions walked between; `against`;
`left_out`, the `count` and the `distance` of the roads it could not cover; `bound`; and what
it read. A circuit is a function of its URL, so it is cached
at the edge like a route.

A malformed request is a 400 that says what is wrong. A region over 500 positions, over 42
tiles of roads with its margin, or over 20,000 roads to cover is a 413: memory grows by about
2 KiB a road over the opened archive (§6), and an isolate has 128 MB for everything.

```sh
cargo run --release -p arpentry-cli -- route circuit data/routing/car.routing region.geojson \
    --variant undirected --classes local,service
```

The page behind `www.arpentry.com` takes the area drawn on the map and shows the circuit, for the
readers it is open to: blue where it
covers a road, dashed orange where it walks between roads, with its totals, its bound and its
elevation profile.

## 6. Measurements

Squares centred on Lausanne (6.6323, 46.5197), laptop, release build, archives read from a
local file. *Between / bound* is the time walked between roads over the bound. Peak is the
whole process's, the opened archive included.

| Profile, square, variant | Roads | Covered | Between | Between / bound | Left out | Time | Peak | Answer |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| car 1 km directed | 741 | 36 km | 15.7 km | 1.06 | 0 | 16 ms | 21 MiB | 0.1 MiB |
| car 1 km undirected | 741 | 21 km | 11.3 km | 2.10 | 0 | 13 ms | 21 MiB | 0.1 MiB |
| car 3 km directed | 6,556 | 340 km | 72.2 km | 1.04 | 0 | 94 ms | 34 MiB | 0.9 MiB |
| car 3 km undirected | 6,556 | 194 km | 103.2 km | 1.96 | 0 | 104 ms | 30 MiB | 0.6 MiB |
| car 7 km directed | 19,826 | 1,122 km | 149.7 km | 1.07 | 80 | 352 ms | 54 MiB | 2.6 MiB |
| car 7 km undirected | 19,906 | 627 km | 355.3 km | 2.02 | 0 | 254 ms | 50 MiB | 2.1 MiB |
| foot 1 km directed | 2,901 | 119 km | 0.1 km | -- | 0 | 27 ms | 33 MiB | 0.3 MiB |
| foot 1 km undirected | 2,901 | 60 km | 18.0 km | 1.83 | 0 | 32 ms | 26 MiB | 0.2 MiB |
| foot 3 km directed | 16,407 | 855 km | 1.4 km | -- | 0 | 76 ms | 53 MiB | 1.9 MiB |
| foot 3 km undirected | 16,407 | 428 km | 126.6 km | 1.79 | 0 | 150 ms | 43 MiB | 1.4 MiB |
| foot 7 km directed | 46,163 | 2,572 km | 4.2 km | -- | 0 | 256 ms | 92 MiB | 5.9 MiB |
| foot 7 km undirected | 46,163 | 1,286 km | 444.9 km | 1.92 | 0 | 1,367 ms | 84 MiB | 4.2 MiB |

- **Reads are one round** of 3 to 8 reads, 0.6 to 3.7 MiB: the snap tiles of the region and
  its margin, near each other in the archive and joined into few reads.
- **Directed is near its bound**: 4 to 7% above, the cost of joining the groups a polygon
  cuts. On foot its bound is zero, and what it walks between is only that joining.
- **Undirected is about twice its bound**, which says more of the bound than of the circuit:
  against the exact matching it was 2.4 to 5.2% above the best (§4).
- **Left out**: a 7 km square by car leaves 80 of 19,826 roads, one-way streets whose way back
  leaves the margin. A wider margin would bring them in at the price of more roads read.

## 7. Next

- **Measure deployed**: a circuit's CPU and memory in wasm, and the limits from them.
- **An exact matching**, if the 2 to 5% matters: Blossom V over each junction's nearest few.
- **The mixed variant** as a heuristic, for a car that covers each street once and keeps to
  one-way streets.
- **k postmen**: a region shared among several vehicles, a natural fit for ruin and recreate
  in `arpentry-vrp`.
- **Turn restrictions**, once routing has them (`docs/routing.md` §9).
- **In the page**: arrows along the line, the area in the URL, and an export of the circuit
  as GPX.
