# Third-party licences

Arpentry Maps is under the Apache License 2.0 ([LICENSE](LICENSE)). This file lists what in
this repository comes from somewhere else, and under what terms. What it took only ideas from
is credited in [NOTICE](NOTICE). It covers the files that are
here. The dependencies Cargo and npm fetch carry their own licences, and the last section says
which of those need attention. The licences of the *data* a map is made from are in
[docs/data.md](docs/data.md).

## What is included

| What | Where | From | Licence |
| --- | --- | --- | --- |
| The basemap's modules | `crates/arpentry-basemap/map`, except `assets` | [Baremaps](https://github.com/baremaps/baremaps), commit `ecbc362`, changed here | Apache-2.0 |
| Ports of Java modules ([docs/porting.md](docs/porting.md)) | `crates/arpentry-osm`, `-dem`, `-pmtiles`, `-maplibre`, `-relief`, `-store` | Baremaps | Apache-2.0 |
| The topology-preserving simplifier | `crates/arpentry-generalize/src/preserve.rs` | [JTS](https://github.com/locationtech/jts) 1.20: its algorithm, rewritten, none of its source | EPL-2.0 or EDL-1.0; taken under EDL-1.0 |
| The R-tree | `crates/arpentry-index/src/rtree.rs` | [rtree.c](https://github.com/tidwall/rtree.c): its structure, rewritten with changes | MIT |
| Test fixtures | `crates/arpentry-osm/tests/data`, except as below, and `crates/arpentry-maplibre/tests/data` | Baremaps | Apache-2.0 |
| The multipolygon grid | `crates/arpentry-osm/tests/data/osm-testdata` | [osm-testdata](https://github.com/osmcode/osm-testdata) | PDDL; its `LICENSE` is beside it |
| The default speeds of a car and a bicycle, most of them | `crates/arpentry-routing/src/profile.rs` | [GraphHopper](https://github.com/graphhopper/graphhopper) | Apache-2.0 |
| The matrices of colour vision deficiency | `crates/arpentry-basemap/map/utils/vision.js` | Machado, Oliveira and Fernandes, [published with their paper](https://www.inf.ufrgs.br/~oliveira/pubs_files/CVD_Simulation/CVD_Simulation.html) | none stated; see *Not verified* |
| The glyphs | `crates/arpentry-basemap/map/assets/fonts` | [Noto](https://fonts.google.com/noto), made into signed distance fields by [openmaptiles/fonts](https://github.com/openmaptiles/fonts); the files are those of [maplibre/demotiles](https://github.com/maplibre/demotiles) | OFL-1.1; its text is `OFL.txt` beside them |
| The icon sprite, and the colours of `openstreetmap.js` that are Carto's | `crates/arpentry-basemap/map/assets/icons`, `map/themes` | [OpenStreetMap Carto](https://github.com/gravitystorm/openstreetmap-carto), by way of Baremaps | CC0-1.0 |
| The logo's compass | `docs/logo.svg` | [Lucide](https://lucide.dev/)'s `drafting-compass`, in white on blue | ISC |

The other fixtures (`crates/arpentry-dem`, `-geoparquet`, `-pmtiles`, `-routing`, `-shapefile`
and `-vrp`) are made up by the scripts beside them or by the tests themselves.

Nothing else is vendored. The viewer `serve` answers with takes MapLibre GL JS (BSD-3-Clause) from
a CDN.

### Not verified

- **The matrices.** Their authors publish the table for use and state no licence. It is a
  table of numbers from a paper, which other libraries carry too.

## Dependencies

Checked on 2026-12-31 from `cargo metadata` and `package-lock.json`: every Cargo package
states a licence, and all of them are permissive or offer a permissive choice. In npm, which
brings Wrangler and nothing else, one does not:

| Package | Licence | Where it is used |
| --- | --- | --- |
| `sharp`'s `libvips` | LGPL-3.0-or-later | an optional package Wrangler brings, for emulating Cloudflare Images, which nothing here uses; it is not deployed |

It is a tool of the build: no copyleft code is in what is deployed. Keep it so: a dependency
under the GPL, the LGPL or the AGPL is not added.

## Licence texts

The Apache License 2.0 is [LICENSE](LICENSE). The PDDL is
[beside its data](crates/arpentry-osm/tests/data/osm-testdata/LICENSE), and the OFL is
[beside the glyphs](crates/arpentry-basemap/map/assets/fonts/OFL.txt). CC0 is at
<https://creativecommons.org/publicdomain/zero/1.0/legalcode>.

### JTS (EDL-1.0)

```text
Eclipse Distribution License - v 1.0

Copyright (c) 2007, Eclipse Foundation, Inc. and its licensors.

All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

  Redistributions of source code must retain the above copyright notice, this
  list of conditions and the following disclaimer.

  Redistributions in binary form must reproduce the above copyright notice,
  this list of conditions and the following disclaimer in the documentation
  and/or other materials provided with the distribution.

  Neither the name of the Eclipse Foundation, Inc. nor the names of its
  contributors may be used to endorse or promote products derived from this
  software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### rtree.c (MIT)

```text
The MIT License (MIT)

Copyright (c) 2020 Joshua J Baker

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### Lucide (ISC)

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```
