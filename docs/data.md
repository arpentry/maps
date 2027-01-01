# The data, and what it asks for

This repository holds no map data. Its code is under the Apache License 2.0; the data a map
is made from is not, and each source sets its own terms. Whoever publishes a map, an archive
or an answer made with this code must meet the terms of the sources it was made from. This
page says which sources the code reads and what each asks, as their own pages said it on 31
December 2026. It is not legal advice: read the source's page before publishing.

| Source | Read by | Licence | What it asks |
| --- | --- | --- | --- |
| [OpenStreetMap](https://www.openstreetmap.org/copyright) | `arpentry import`, `arpentry route build` | [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/) | credit "© OpenStreetMap contributors"; a database derived from it that is made public is offered under the ODbL |
| [Water polygons and icesheet](https://osmdata.openstreetmap.de/info/license.html) of osmdata.openstreetmap.de | `arpentry import` | ODbL 1.0 | as OpenStreetMap |
| [Overture Maps](https://docs.overturemaps.org/attribution/) | `arpentry import --overture`, `arpentry route build` | by theme: base, buildings, divisions and transportation under the ODbL; places under CDLA-Permissive-2.0 and others; addresses under the licence of each country's register | credit "© OpenStreetMap contributors, Overture Maps Foundation", and the credits its attribution page lists for the themes used |
| [ESA WorldCover](https://esa-worldcover.org/), as Overture's land cover | `arpentry import --overture` | CC BY 4.0 | the sentence in `flavor.js`, as it is written |
| [Canopy height](https://registry.opendata.aws/dataforgood-fb-forestsv2/) of Meta and the World Resources Institute | `scripts/canopy.sh`, `arpentry import --at-least` | CC BY 4.0 | credit its authors, and Vantor for the imagery |
| [Mapterhorn](https://mapterhorn.com/attribution/) terrain | `arpentry-relief`, `arpentry route build --elevation` | an open licence for each elevation model it is made of | credit Mapterhorn, whose attribution page lists the models |
| [GEBCO](https://www.gebco.net/data-products/gridded-bathymetry-data) grid | `arpentry-relief --relief bathymetry` | public domain, with conditions of use | credit the GEBCO Bathymetric Compilation Group and name the grid's year |
| [Wikidata](https://www.wikidata.org/wiki/Wikidata:Licensing) | `arpentry wikidata`, `arpentry landmarks` | CC0 1.0 | nothing |
| [Wikimedia Commons](https://commons.wikimedia.org/wiki/Commons:Licensing) files | `arpentry wikidata` | each file its own | credit each picture's author and licence; a file without a licence the crate knows is left out |
| [Wikipedia](https://en.wikipedia.org/wiki/Wikipedia:Copyrights) articles | the places Worker, as it answers | CC BY-SA 4.0 | credit the article, its revision and its licence, which the answers carry |

## How the credits reach the map

A basemap's credits are written in its document: `crates/arpentry-basemap/map/flavor.js` has
those of the source, `map.js` those of Mapterhorn and GEBCO. `arpentry compile` puts them in the
tile description, and MapLibre shows them in its attribution control. Leave that control on.
Change the credits in the document when you change what the map is made from.

An archive of tiles, a gazetteer or a routing archive built from OpenStreetMap or from the
ODbL themes of Overture is a database derived from them. The ODbL sets what publishing one, or
publicly using it, asks of you.
