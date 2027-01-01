-- Writes `segments.parquet` with DuckDB and its spatial extension:
--
--     duckdb < generate.sql
--
-- Five rows in the columns of the `segment` type of Overture's transportation theme that a
-- routing graph is made from, nested as Overture nests them. A street runs east through
-- three connectors and is one-way over its second half; a footway crosses it at the middle
-- one; a road under construction and a railway meet it too, and are no way to go.

LOAD spatial;

CREATE TYPE scope AS STRUCT(heading VARCHAR, mode VARCHAR[]);

COPY (SELECT * FROM (VALUES
    ('road', 'residential',
     [{'connector_id': '00000000-0000-4000-8000-000000000001', 'at': 0.0::DOUBLE},
      {'connector_id': '00000000-0000-4000-8000-000000000002', 'at': 0.5},
      {'connector_id': '00000000-0000-4000-8000-000000000003', 'at': 1.0}],
     NULL::STRUCT("values" VARCHAR[], "between" DOUBLE[])[],
     [{'access_type': 'denied', 'when': {'heading': 'backward', 'mode': NULL}::scope,
       'between': [0.5::DOUBLE, 1.0]}],
     [{'max_speed': {'value': 50, 'unit': 'km/h'}, 'between': NULL::DOUBLE[]}],
     ST_GeomFromText('LINESTRING(7 46, 7.001 46, 7.002 46)')),
    ('road', 'footway',
     [{'connector_id': '00000000-0000-4000-8000-000000000004', 'at': 0.0},
      {'connector_id': '00000000-0000-4000-8000-000000000002', 'at': 0.5},
      {'connector_id': '00000000-0000-4000-8000-000000000005', 'at': 1.0}],
     NULL, NULL, NULL,
     ST_GeomFromText('LINESTRING(7.001 45.999, 7.001 46, 7.001 46.001)')),
    ('road', 'primary',
     [{'connector_id': '00000000-0000-4000-8000-000000000003', 'at': 0.0},
      {'connector_id': '00000000-0000-4000-8000-000000000005', 'at': 1.0}],
     [{'values': ['is_under_construction'], 'between': NULL}], NULL, NULL,
     ST_GeomFromText('LINESTRING(7.002 46, 7.001 46.001)')),
    ('rail', 'standard_gauge',
     [{'connector_id': '00000000-0000-4000-8000-000000000001', 'at': 0.0},
      {'connector_id': '00000000-0000-4000-8000-000000000004', 'at': 1.0}],
     NULL, NULL, NULL,
     ST_GeomFromText('LINESTRING(7 46, 7.001 45.999)')),
    ('road', 'residential', NULL, NULL, NULL, NULL, NULL)
) t(subtype, class, connectors, road_flags, access_restrictions, speed_limits, geometry))
TO 'segments.parquet' (FORMAT PARQUET, COMPRESSION ZSTD);
