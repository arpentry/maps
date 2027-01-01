-- Writes the GeoParquet fixtures under this directory with DuckDB and its spatial
-- extension, as scripts/planet/run.sh writes Overture's land cover:
--
--     duckdb < generate.sql
--
-- The rows have the shape of Overture's: a geometry, text, and columns no tag can carry,
-- a struct and a list among them.

LOAD spatial;

CREATE TABLE features AS SELECT * FROM (VALUES
    (1, 'forest', {'min_zoom': 0, 'max_zoom': 7}, ['ESA WorldCover'], 0.5::DOUBLE, true, DATE '2020-01-01',
     ST_GeomFromText('POLYGON((0 0, 1 0, 1 1, 0 1, 0 0))')),
    (2, 'snow', {'min_zoom': 0, 'max_zoom': 7}, [], 1.5, false, NULL,
     ST_GeomFromText('MULTIPOLYGON(((2 2, 3 2, 3 3, 2 3, 2 2)), ((4 4, 8 4, 8 8, 4 8, 4 4), (5 5, 5 7, 7 7, 7 5, 5 5)))')),
    (3, NULL, NULL, NULL, NULL, NULL, NULL,
     ST_GeomFromText('POLYGON((-10 -10, -9 -10, -9 -9, -10 -9, -10 -10))')),
    (4, 'crop', {'min_zoom': 8, 'max_zoom': 15}, ['ESA WorldCover'], 2.5, true, DATE '2021-06-30',
     NULL)
) t(rank, subtype, cartography, sources, share, checked, surveyed, geometry);

COPY features TO 'features.parquet' (FORMAT PARQUET, COMPRESSION ZSTD);
COPY features TO 'features_snappy.parquet' (FORMAT PARQUET, COMPRESSION SNAPPY);

-- Parquet, but not GeoParquet: the same geometries as bytes, without the `geo` metadata.
COPY (SELECT subtype, ST_AsWKB(geometry)::BLOB AS geometry FROM features)
    TO 'plain.parquet' (FORMAT PARQUET);

-- Nested columns, as Overture's themes carry them: names in a struct with a map, the tags a
-- feature was made from in a map, and flags as a list of structs.
COPY (SELECT * FROM (VALUES
    ({'primary': 'Rhône', 'common': MAP {'de': 'Rhone', 'it': 'Rodano'}},
     MAP {'waterway': 'river'}, [{'values': ['is_bridge'], 'between': [0.0::DOUBLE, 0.5]}],
     ST_GeomFromText('LINESTRING(0 0, 1 1)')),
    (NULL, NULL, NULL, ST_GeomFromText('LINESTRING(2 2, 3 3)'))
) t(names, source_tags, flags, geometry)) TO 'nested.parquet' (FORMAT PARQUET, COMPRESSION ZSTD);
