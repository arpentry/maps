# Test fixture

`tiles.pmtiles` is written by `generate.py` (`python3 generate.py`) from the
[specification](https://github.com/protomaps/PMTiles/blob/main/spec/v3/spec.md), with none of this
crate's code. It holds four gzipped vector tiles over zooms 0 and 1 in three entries: one content
alone, one that a run of two tiles shares, and one entry that points back at the first content.

`tests/interop.rs` checks the other way: archives written here against the `pmtiles` command line
tool from [go-pmtiles](https://github.com/protomaps/go-pmtiles). It reports being skipped when the
tool is not installed. `pmtiles verify` accepts this fixture too.
