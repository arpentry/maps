# Segments fixture

`segments.parquet` is written by `generate.sql` with DuckDB and its spatial extension
(`duckdb < generate.sql`). Its five rows are made up, in the columns of the `segment` type
of Overture Maps' transportation theme that `arpentry_routing::overture` reads, nested as
Overture nests them: a street that is one-way over its second half, a footway that crosses
it at a connector, a road under construction, a railway, and a row without a geometry.
