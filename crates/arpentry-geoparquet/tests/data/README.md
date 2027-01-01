# GeoParquet fixtures

Written by `generate.sql` with DuckDB and its spatial extension (`duckdb < generate.sql`),
the writer `scripts/planet/run.sh` hands Overture's land cover to the import through. The
four rows have the shape of Overture's: a geometry beside text, numbers, a boolean, and
columns a tag cannot carry as they are.

| File | Exercises |
| --- | --- |
| `features.parquet` | ZSTD, as Overture and `run.sh` write; a polygon, a multipolygon with a hole, a null geometry; a struct, a list and a date beside the scalars |
| `features_snappy.parquet` | The same rows under Snappy, DuckDB's default |
| `plain.parquet` | Parquet without the `geo` metadata, the geometries as bare bytes |
| `nested.parquet` | A struct holding a map, a map, and a list of structs, with a row where each is null |
