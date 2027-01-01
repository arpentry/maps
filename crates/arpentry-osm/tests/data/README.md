# Test fixtures

Copied from the Java `baremaps` project (Apache-2.0), which generated them with `osmium`:

| File | What it is |
| --- | --- |
| `sample.osm.xml`, `sample.osm.pbf` | The same small dataset in both formats. |
| `state.txt` | A replication state file. |
| `002.osc.xml`, `004.osc.xml` | Change files; `004` deletes entities. |
| `osm-testdata/` | The grid tests of [osm-testdata](https://github.com/osmcode/osm-testdata), as the Java project vendors them. |

`osm-testdata/` holds 130 cases, each a tiny dataset in both formats (`data.osm`,
`data.osm.pbf`) with the geometries it should produce (`nodes.wkt`, `ways.wkt`, the `areas`
of `test.json`) and a `result` saying whether the data is `valid`. It is published under the
Public Domain Dedication and License, a copy of which is `osm-testdata/LICENSE`.

Two suites read it: `tests/osm_testdata.rs` here checks the geometry builders, and
`crates/arpentry-import/tests/osm_testdata.rs` checks the import the pipeline reads.
