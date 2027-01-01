# Test fixture

`huts` is a shapefile written by `generate.py` (`python3 generate.py`) from the descriptions of its
formats, with made-up places:

| File | What it is |
| --- | --- |
| `huts.shp` | Two point features, in degrees. |
| `huts.shx` | Their index, which the reader does not need. |
| `huts.dbf` | Their attributes, one column of each kind a table commonly holds: whole and decimal numbers, text and a date. |
| `huts.prj` | The geographic coordinate system, as ESRI well-known text. |
| `huts.cpg` | The charset of the attributes, UTF-8. |

`tests/reader.rs` reads the set as a whole, with and without its sidecars and its index,
and in either case of its extensions.
