#!/usr/bin/env bash
# Reads the part of an Overture release that meets a box, one Parquet file per type, as
# Overture publishes it. The directory is then what
# `arpentry-basemap import <directory> <data> --overture` reads.
#
#     fetch.sh <release> <xmin> <ymin> <xmax> <ymax> <directory>
set -euo pipefail
readonly RELEASE=$1 XMIN=$2 YMIN=$3 XMAX=$4 YMAX=$5 OUT=$6
readonly BUCKET="s3://overturemaps-us-west-2/release/$RELEASE"
readonly TYPES=(
    transportation/segment buildings/building buildings/building_part
    base/water base/land base/land_use base/infrastructure base/land_cover
    places/place divisions/division divisions/division_area divisions/division_boundary
    addresses/address
)
mkdir -p "$OUT"
for type in "${TYPES[@]}"; do
    name=${type#*/}
    [[ -e $OUT/$name.parquet || -e $OUT/$name.none ]] && continue
    # The files are sorted in space and each row group records the box of its rows, so the
    # condition on `bbox` is what keeps the read to the groups that meet the box.
    duckdb -c "
        LOAD httpfs; LOAD spatial; SET s3_region = 'us-west-2';
        COPY (
            SELECT * FROM read_parquet('$BUCKET/theme=${type%/*}/type=$name/*.parquet')
            WHERE bbox.xmin <= $XMAX AND bbox.xmax >= $XMIN
              AND bbox.ymin <= $YMAX AND bbox.ymax >= $YMIN
        ) TO '$OUT/$name.parquet.part' (FORMAT parquet);"
    # A type with nothing in the box is written as a table without rows, which says nothing
    # of its geometries and so is no GeoParquet to import: a mark that it was read stands
    # for it.
    if [[ $(duckdb -noheader -list -c "SELECT count(*) FROM read_parquet('$OUT/$name.parquet.part')") == 0 ]]; then
        rm "$OUT/$name.parquet.part"
        touch "$OUT/$name.none"
        echo "$name: nothing in the box" >&2
        continue
    fi
    mv "$OUT/$name.parquet.part" "$OUT/$name.parquet"
    echo "$name: $(du -h "$OUT/$name.parquet" | cut -f1)" >&2
done
