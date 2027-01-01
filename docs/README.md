# Documentation

How each part works and why. The root [README](../README.md) says what the project is, and the
crates document their own interfaces (`cargo doc`). Many of these pages began as proposals: each
says at its top what of it is built.

## Using it

| Page | What it answers |
| --- | --- |
| [basemap.md](basemap.md) | How do I draw the basemap for a region? The data it reads, the commands, and its two flavors |
| [quickstart/map.json](quickstart/map.json) | The smallest map document, which the README's quickstart draws |
| [planet.md](planet.md) | How is the world built, on one large server? |
| [deploying.md](deploying.md) | Which Workers are there, and how do I deploy my own, or build one on them? |
| [data.md](data.md) | What does each source of data ask of whoever publishes a map made from it? |

## How it works

| Page | What it describes | State |
| --- | --- | --- |
| [pipeline.md](pipeline.md) | Collections, recipes, chains, the map document and the renderer: how tiles are made | built, but for updates (§13) |
| [serving.md](serving.md) | How the zooms past the archive's deepest are cut from it | built in part; it says which |
| [search.md](search.md) | The gazetteer: a prefix answered from an archive in a few reads | built |
| [wikidata.md](wikidata.md) | The archive of what Wikidata says of the map's places | built |
| [routing.md](routing.md) | Routes from an archive read a few blocks at a time, and what each version of it measured | built for a car; the bike's and the walker's are not served |
| [tours.md](tours.md) | The tours of a fleet | built |
| [circuits.md](circuits.md) | A closed walk over every road of a region | built |
| [api-keys.md](api-keys.md) | Whom the services answer: API keys and readers' tokens, and how far each can be trusted | built; no limit per key |
| [porting.md](porting.md) | What was ported from Baremaps, and how it differs | |
| [design-principles.md](design-principles.md) | The defaults for writing and reviewing code here | |

[Routing a continent from a file it cannot hold](https://www.arpentry.com/blog/routing-a-continent)
tells the story of the routing archive, as an essay with live figures.

## Planned

| Page | What it proposes |
| --- | --- |
| [planet-next.md](planet-next.md) | What the first build of the planet measured, what was changed since, and what is left |
| [distributed.md](distributed.md) | The world built on many machines that share a bucket. None of it is built |
