# Tours

An investigation and a prototype, written 2026-10-08. It asks whether vehicle routing
problems -- the travelling salesman, deliveries with capacities and time windows, pickups and
deliveries -- can be solved in this tree over our own roads, and in a Worker, the way routes
are (`docs/routing.md`). It can. The
solver is `crates/arpentry-vrp`. `Router::matrix` in `crates/arpentry-routing` measures the
travel times it plans over. `POST /{generation}/{profile}/tours` on the routes Worker joins
the two. Numbers come from a 10-core laptop
and from `wrangler dev` with the Swiss car archive; those measured since on the planet's
archives, deployed, are in `docs/routing.md` §12.

## 1. One problem

The problems above have a literature each, and
[jsprit](https://github.com/graphhopper/jsprit) showed that one model and one search answer
them all. That is the idea taken from it. The model here is as small as it can be and still say
them:

| What is asked | How it is said |
| --- | --- |
| A delivery, a collection, a visit | `Task::Service`, one stop, with what is loaded for it at the start and what it adds to the load, either possibly zero |
| Something carried from one stop to another | `Task::Shipment`: the same vehicle, picked up before delivered |
| When, and for how long | a window and a duration per stop; a stop starts within its window |
| How much fits | `Load`, up to 4 quantities, fixed so that it is a copyable value |
| Who can | `Skills`, a set of at most 64 |
| A vehicle's day | `Vehicle { start, end: Option, shift }`: an open tour has no end |
| What it costs | `Costs { fixed, per_second, per_metre }` |
| A fleet | a list of vehicles; JSON `count` repeats one |
| A plan to start from | `solve_from` with `Given` tours, taken in their order as far as each keeps its windows, shift and capacity; JSON `initial` |

Left out: breaks, multiple windows per stop, priorities, time-dependent costs, maximum ride
time. Each is an addition to `Tour`'s states or a new ruin, not a change of shape.

## 2. The search

**Weighing an insertion** is what a search does all day, so a `Tour` keeps what makes it a look
at two neighbours rather than a walk: when each stop starts, the latest it could start without
making a later one late, the load on every leg, and the most carried before and after it.

**An iteration** ruins the current solution and recreates it, which is large neighbourhood
search as Shaw and then Schrimpf and others proposed it. A ruin is drawn evenly of four:

- `Random`: jobs anywhere.
- `Radial`: a job and its nearest.
- `Worst`: the jobs whose removal saves the most, each saving counted for a share of it drawn at
  random, so that the same ones do not always go.
- `Strings`: runs of stops from a few tours near one another, after Christiaens and Vanden
  Berghe.

Each takes out any number of jobs up to two fifths of them, and 40 at most. Then a recreate
puts them back one at a time, each where it costs least: three times in four the job that
loses most by waiting first -- what its second best tour adds to the best, or anything at all
where it has only one -- and otherwise in a random order. An iteration blurs the costs it
weighs, by an amount of its own up to a tenth of the dearest leg.

**What is kept.** The result becomes the current solution if it costs no more than the best one
and an allowance, 8% of what the best one drives at first and nothing at the end. This is
Dueck's record-to-record travel with an allowance that shrinks: the search is never far from
the best, and has no temperature to set for a problem's units.

**A job left undone** costs as much as the dearest plan there could be, every stop and every
vehicle's way home driven by the dearest leg. So no saving is worth a job, whatever the costs
are, and one is left only where the search found no tour for it.

The settings were chosen on 36 generated problems over six seeds each. They matter little:
halving or doubling the allowance moved the mean length by less than 0.2%.

**What must be different in a Worker.** A Worker has no threads, no source of entropy a crate
can reach without JavaScript, and a clock that does not move while it computes: `Date.now()`
advances only across I/O, which is a Spectre mitigation. So the search is single-threaded,
draws from its own `SplitMix64` seeded by the request (the same answer anywhere), and stops
after a number of iterations or when an observer says so. A time budget would be one it never
spends. The solver has no dependency beyond serde, serde_json and thiserror -- the roads are
behind the `routing` feature -- and builds for
`wasm32-unknown-unknown` as it is.

### Quality

`crates/arpentry-vrp/tests/benchmarks.rs` makes three problems from a seed, of the kinds and
the sizes of the classic benchmarks, and solves each over seven seeds in the default 2,000
iterations. Two are planted: the tours are drawn first and the windows put around them, so a
good plan is known without a solver.

| Problem | Known | Found | Vehicles | Time |
| --- | --- | --- | --- | --- |
| 100 deliveries within windows | 10,987.37 | 10,987.37 | 10 | 0.1 s |
| 50 deliveries within a capacity | 8,378.70 | 8,396.68 to 8,460.10 | 6 | 0.06 s |
| 50 shipments within windows | 11,066.73 | 11,066.73 | 10 | 0.06 s |

The length known for the shipments is that of the planted tours. For the windows it is 0.7%
shorter than the planted tours, and every seed ends at it. For the capacity it is where forty
runs of 50,000 iterations ended, and 2,000 iterations come within 1%. A test checks every
solution from scratch: each job done once, each time
recomputed from the matrix and within its window, each load within capacity, each shipment
picked up first. Small salesmen are checked against every order.

Three classic instances, which are not copied here, were run once over 24 seeds. Solomon's C101
and Li and Lim's lr101 ended at the best known length every time; Christofides, Mingozzi and
Toth's vrpnc1, 50 customers and no windows, ended 0.5% above it on average and 2.6% at worst.

```sh
cargo test --release -p arpentry-vrp --test benchmarks -- --ignored --nocapture
```

A fleet is at most 1,000 vehicles, counted after `count` repeats them, and a vehicle that states no
capacity carries at most 2^31 - 1 of each quantity.

## 3. The matrix over our roads

A solver needs the time between every pair of its places. Asked as routes, that is n² routes
of three to five rounds each: 10,000 routes for a hundred places. The CCH makes it far
cheaper. In `docs/routing.md` §3.D, a search from `v` climbs `v`'s ancestors in the
elimination tree and nothing else, and two climbs meet at the ancestors their ends share. So
`Router::matrix`:

1. snaps every point in one round of snap tiles (a second only for points far from a road);
2. reads the blocks each vertex where a point enters or leaves the graph climbs through, a
   batch of vertices at a time, in two rounds a batch: the pieces above them, which vertices
   near one another share and which are kept while the batch climbs, then the block that holds
   each vertex, which passes through;
3. climbs once from each such vertex, up its upward arcs and down its downward ones, keeping
   the weights to its ancestors sorted by vertex;
4. joins, for every pair, the up-climb of the one with the down-climb of the other in one walk
   along both, and takes the edge itself where both points lie on one edge.

That is n climbs, not n² searches. The rounds of reads follow the batches, not n: a batch
holds the points whose pieces fit in 8 MiB, one for a town and many for a country
(`docs/routing.md` §12). The times are
exactly those `route` answers: a test compares every pair of 14 points on all three profiles,
a repeated point and an unreachable one included. No path is unpacked, so the matrix has no
distances. A tour's distance is the sum of its legs' routes, which the page asks anyway to
draw them.

Measured on the Swiss car archive (laptop, cold), before version 6 of the format and before
the points climbed in batches, when three rounds read everything:

| Problem | Places | Rounds | Reads | Waves | Read | Matrix and 2,000 iterations | Peak RSS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 25 stops in Lausanne, 1 vehicle | 26 | 3 | 14 | 3 | 1.8 MiB | 77 ms | |
| 60 stops, windows, capacity, 4 vehicles | 61 | 3 | 16 | 3 | 3.0 MiB | 181 ms | |
| 100 stops, windows, capacity, 6 vehicles | 101 | 3 | 18 | 3 | 3.4 MiB | 346 ms | 29 MB |
| 200 places spread over Switzerland | 201 | 3 | 282 | 47 | 25.6 MiB | 999 ms | 35 MB |

The peak includes the opened archive and the process. In a city, points share leaves, so a
hundred places cost what one route does. Spread over a country, every point is a chain of its
own. At the ~130 ms a wave that `docs/routing.md` *Waves* measured deployed, 47 waves would
be about six seconds of R2: the cost to watch. Under `wrangler dev` the same answers came back
identical to the native ones, in 0.6 s for the 100 stops and 1.6 s for the 200 places.

## 4. The Worker and the page

`POST /{generation}/{profile}/tours` on `routes.arpentry.com` takes the JSON of
`crates/arpentry-vrp/src/json.rs`. Locations are `[lon, lat]`, times seconds from the start of
the day, and every field but ids and locations has a default. It answers each tour's stops
with their arrival, start and departure, the jobs left undone, and what the matrix read.
`/routes.json` names the endpoint as each profile's `tours`; the Worker serves one profile, the
car's. The answer is not cached: a
problem is a body. A request is limited to 200 distinct places, 2,000 iterations and 256 KiB.

```sh
TOURS=$(curl -s https://routes.arpentry.com/routes.json | jq -r '.car.tours')
curl -s -X POST "$TOURS" -H 'Content-Type: application/json' -d '{
  "vehicles": [{ "id": "van", "start": [6.6323, 46.5197], "capacity": [3], "count": 2 }],
  "jobs": [{ "id": "a", "location": [6.6262, 46.5089], "delivery": [1] },
           { "id": "b", "location": [6.6418, 46.5229], "delivery": [1] },
           { "id": "c", "location": [6.5960, 46.5240], "delivery": [1] }] }'
cargo run --release -p arpentry-cli -- route tours data/routing/car.routing problem.json
```

**Editing a plan.** The answer starts from the tours `initial` names, if any, as jsprit
starts from initial routes. With `"iterations": 0` it is those tours timed, and any job they
leave out inserted where it costs least, with nothing reordered. That is how the page edits
a plan: it sends the tours as the reader left them after every edit, and asks for
iterations only when the reader asks to optimize, and then starting from the edited plan.

The page behind `www.arpentry.com` plans up to 150 stops for one to eight vehicles, for the
readers it is open to, each vehicle taking at most an even share of the stops. Total travel time is what the solver minimises, so
without the share one vehicle would do everything, and that would be optimal.

## 5. Next

- **Measure deployed.** The CPU of 2,000 iterations in wasm, which `wrangler dev` puts at
  under twice native. The matrix has been: 200 places over France are 90 waves
  (`docs/routing.md` §12).
- **Fewer reads for spread points.** Points in many leaves read a block each, and a batch reads
  again the highest pieces it shares with the one before. Keeping those from one batch to
  the next would cut both the rounds and the bytes.
- **Distances.** A second metric customized for length would give the matrix distances, and
  the solver costs per kilometre, at the price of a second weight column per archive.
- **More of the problem.** Breaks, several windows per stop, priorities, and a vehicle switch move,
  in roughly that order of usefulness.
- **In the page.** Windows and loads per stop, a shift per vehicle, and a link to a plan.
  Today the stops live as long as the page does.
