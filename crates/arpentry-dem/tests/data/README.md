# GeoTIFF fixtures

Written by `generate.py` with GDAL (`python3 generate.py`, with the `osgeo` bindings
installed). Each holds a value linear in its pixel position, so `tests/geotiff.rs` states
what every sample should be from the placement alone.

| File | Exercises |
| --- | --- |
| `linear_4326.tif` | Geographic, `Float32`, tiled 16 by 16 under LZW, a no-data patch |
| `linear_3857.tif` | Web Mercator, `Int16` with a horizontal predictor under Deflate, BigTIFF, placed at pixel centres |
| `rotated_4326.tif` | A rotated placement, stored as a transformation matrix |
| `no_crs.tif` | Placed, but in no declared reference system |
| `epsg_2056.tif` | Placed in a reference system the reader cannot project from |
| `bands.tif` | Three bands |
