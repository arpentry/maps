#!/usr/bin/env bash
#
# Fetches the canopy height map of an area: the files of Meta and WRI's map that meet it, for
# `arpentry-basemap import <directory> <data> --name canopy_height --at-least 3` to read.
#
#     scripts/canopy.sh <west> <south> <east> <north> <directory>
#     scripts/canopy.sh 6.34 46.32 7.02 46.55 inputs/canopy      # Lausanne to Montreux, 260 MB
#
# The map is published as one GeoTIFF per tile of zoom 10 of the Web Mercator pyramid, named by
# the tile's quadkey, at about 1.2 m a pixel: 213,000 files and some 24 TB for the world, each
# from 5 to 250 MB by how much of it is forest. A file that is there is not fetched again, and a
# tile the map has no file for, the open sea, is passed over.
#
# The map is licensed CC BY 4.0: https://registry.opendata.aws/dataforgood-fb-forestsv2/

set -euo pipefail

readonly SOURCE=https://dataforgood-fb-data.s3.amazonaws.com/forests/v2/global/dinov3_global_chm_v2_ml3/chm

[[ $# -eq 5 ]] || {
    echo "usage: $0 <west> <south> <east> <north> <directory>" >&2
    exit 2
}
readonly DIRECTORY=$5
mkdir -p "$DIRECTORY"

# The quadkeys of the tiles of zoom 10 that meet the bounds, one a line.
quadkeys() {
    python3 - "$@" <<'PYTHON'
import math, sys

west, south, east, north = map(float, sys.argv[1:5])
ZOOM = 10
side = 2 ** ZOOM

def column(lon):
    return min(side - 1, max(0, int((lon + 180) / 360 * side)))

def row(lat):
    y = (1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2
    return min(side - 1, max(0, int(y * side)))

for y in range(row(north), row(south) + 1):
    for x in range(column(west), column(east) + 1):
        print("".join(str((x >> bit & 1) + 2 * (y >> bit & 1)) for bit in range(ZOOM - 1, -1, -1)))
PYTHON
}

quadkeys "$1" "$2" "$3" "$4" | while IFS= read -r quadkey; do
    file=$DIRECTORY/$quadkey.tif
    [[ -e $file ]] && continue
    status=$(curl -sS -o "$file.part" -w '%{http_code}' "$SOURCE/$quadkey.tif")
    case $status in
        200) mv "$file.part" "$file"; echo "fetched $quadkey.tif" >&2 ;;
        403 | 404) rm -f "$file.part" ;;
        *) rm -f "$file.part"; echo "cannot fetch $quadkey.tif: HTTP $status" >&2; exit 1 ;;
    esac
done
