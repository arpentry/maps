#!/usr/bin/env bash
#
# Builds the archives of the planet on the server `setup.sh` prepared (docs/planet.md): the
# commands a laptop builds Switzerland's with, run one after the other on one machine.
#
#     scripts/planet/run.sh                        # every stage, in order
#     scripts/planet/run.sh relief                 # one stage; this one, beside a build
#     scripts/planet/run.sh --from derive          # the map again, and what is built from it
#     scripts/planet/run.sh                        # while it runs: follow it again
#     scripts/planet/run.sh --stop                 # stop it
#     ARPENTRY_FLAVOR=overture scripts/planet/run.sh   # the Overture flavor, beside the other
#
# The build runs in the background, in a session of its own under nohup: no Ctrl-C reaches it
# and no closed ssh connection ends it. The command that starts it, or finds it running,
# follows its log until it ends, and Ctrl-C stops the following, never the build.
#
# The stages, each with a log in <root>/logs:
#
#     build    the two programs, from this tree
#     fetch    the water polygons, the Antarctic ice sheet, Mapterhorn's elevation and
#              GEBCO's grid; the planet and four of Wikimedia's dumps in the OpenStreetMap
#              flavor; Overture's themes, its land cover among them, in the Overture flavor
#     gebco    GEBCO's grid encoded as an archive of Terrarium tiles, to zoom 8
#     relief   the land and the sea floor traced into relief/terrain and relief/bathymetry
#     import   the water polygons, the ice sheet and the planet or, in the Overture flavor,
#              Overture's themes and the canopy in inputs/canopy, if any, read into
#              collections
#     derive   the basemap's recipes and chains
#     export   out/planet.pmtiles, zooms 0 to 14 with the deeper zooms' content at 14,
#              checked by `pmtiles verify`
#     search   the places collection and out/planet.gazetteer, the archive search reads
#     items    out/planet.items, what Wikidata and Commons say of the items the places link to
#     routing  out/routing/car.routing, the roads a car's route is asked of, laid on
#              Mapterhorn's elevation
#
# Every step writes a mark once it succeeds and is skipped when its mark is there, so a run
# that stops starts again at the step that stopped it. `--from <stage>` forgets the marks of
# that stage and of every stage built from its work. A file put in place of a download
# beforehand -- a gebco.pmtiles in inputs/gebco, say -- is used as it is.
#
# Each program's wall time, CPU time and peak resident memory go to logs/measures.tsv. Peak
# memory counts the pages of the mapped collections that were resident, not only what the
# program allocated.
#
# The Overture flavor is built in <root>/overture, its collections in `data` and its archives
# in `out` there, from the same downloads and the same relief, so the two flavors stand side
# by side and neither build touches the other's. Its gazetteer is built from Overture's own
# places, divisions, streets and addresses, and its routing from Overture's segments: neither
# reads OpenStreetMap's planet.
#
# What the stages write goes to the bucket with `upload.sh`, beside this script.

set -euo pipefail
# shellcheck source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

# The stages in the order they run, and the stages each is built from the work of, which is
# what `--from` goes by. The relief and the collections are made apart and meet in the
# export; the search's recipes are the map's program's, so it follows the derive; and the
# routing reads the planet and the elevation as they were downloaded, and nothing the others
# make. Everything starts at the first stage, the downloads too, which are kept all the same:
# a file that is there is not fetched again.
readonly STAGES=(build fetch gebco relief import derive export search items routing)
declare -rA BUILT_FROM=(
    [fetch]=build
    [gebco]=fetch [relief]=gebco
    [import]=fetch [derive]=import [export]='derive relief'
    [search]=derive [items]=search
    [routing]=fetch
)
# The job the relief is traced as when it is asked for alone (`run.sh relief`).
readonly TRACING=tracing
readonly PLANET_URL=https://planet.openstreetmap.org/pbf/planet-latest.osm.pbf
readonly MAPTERHORN_URL=https://download.mapterhorn.com/planet.pmtiles
# Mapterhorn publishes each archive's checksum in this list, and nowhere beside the file.
readonly MAPTERHORN_LIST=https://download.mapterhorn.com/download_urls.json
readonly WATER_URL=https://osmdata.openstreetmap.de/download
# The Overture release the Overture flavor is drawn from, and where. The recipes read its
# schema as this release words it, so the release is named rather than looked up, and a
# newer one is a change to this name. Overture keeps a release some two months.
readonly OVERTURE_RELEASE=2026-11-18.0
readonly OVERTURE_URL=https://overturemaps-us-west-2.s3.amazonaws.com
# The types of Overture's themes the import reads (`crates/arpentry-import/src/overture.rs`),
# as `<theme>/<type>`: 596 GB in 987 files in release 2026-10-21.0, of which the buildings are 277
# and the land cover 109. The map draws one band of the land cover, 26,293 polygons of 123
# million, and the band lies in nearly every row group of its files, so all of them are
# fetched and read like the rest, and the recipe keeps the band. Not the connectors, which
# say where segments meet and draw nothing, nor the bathymetry, which the relief draws from
# GEBCO.
readonly OVERTURE_TYPES=(
    transportation/segment buildings/building buildings/building_part
    base/water base/land base/land_use base/infrastructure base/land_cover
    places/place divisions/division divisions/division_area divisions/division_boundary
    addresses/address
)
readonly GEBCO_URL='https://dap.ceda.ac.uk/bodc/gebco/global/gebco_2026/ice_surface_elevation/netcdf/GEBCO_2026.zip?download=1'
# Wikimedia lists its dumps' runs and publishes their checksums; a mirror serves the files.
# Wikimedia itself allows a client 3 connections and throttles each to a few MB/s, more than
# half a day for the 252 GB these are, where the mirror sent them at 60 to 80 MB/s. Its
# policy asks a client to say what it is.
readonly WIKIMEDIA_URL=https://dumps.wikimedia.org
readonly WIKIMEDIA_MIRROR=https://dumps.wikimedia.your.org
readonly WIKIMEDIA_AGENT='planet-build/1.0 (scripts/planet/run.sh)'
# The deepest zoom written. The tiles Worker cuts the zooms past it out of this one, so the
# export writes it in `--mode custom`: with what the map draws at every deeper zoom, the
# icons, the house numbers, the arrows and the heights the buildings stand to, none of which
# is drawn at 14 and all of which a cut can only find there.
readonly MAXZOOM=14
readonly MAP=$TREE/crates/arpentry-basemap/map/map.js
# How many routes of the car's hierarchy, and as many of its archive, are compared with
# Dijkstra's algorithm on the graph before the routing is called built. Dijkstra walks most
# of a continent for one answer: Germany's 300 took 9 minutes, and the planet's graph is
# some sixteen times Germany's.
readonly ROUTING_CHECK=20

usage() {
    cat >&2 <<EOF
usage: run.sh [--from <stage>] [<stage>...]
       run.sh --stop

  starts the build in the background, or finds it running, and follows its log;
  Ctrl-C stops the following and the build goes on
  stages, in order: ${STAGES[*]}
  with none named, every stage; a step done before is skipped
  --from   forget what this stage and the stages built from it did, so they run again
  --stop   stop the build
EOF
    exit 2
}

is_stage() {
    local stage
    for stage in "${STAGES[@]}"; do [[ $stage == "$1" ]] && return 0; done
    return 1
}

# once <step> <command...>: runs the command unless the step's mark says it succeeded.
# A step is named after its stage, `<stage>` or `<stage>.<what>`, so that `--from` finds it.
once() {
    local name=$1 mark
    mark=$(mark "$1")
    shift
    if [[ -e $mark ]]; then
        say "== $name: done before"
        return 0
    fi
    say "== $name"
    STEP=$name
    "$@"
    touch "$mark"
}

# timed <program...>: runs a program, and writes down what it took.
timed() {
    local times=$TMP/time.$$ status=0
    say "\$ $*"
    /usr/bin/time -f '%e %U %S %M' -o "$times" "$@" || status=$?
    if [[ -s $times ]]; then
        [[ -e $LOGS/measures.tsv ]] ||
            printf 'date\tstep\tstatus\twall_s\tcpu_s\tpeak_rss_gb\tprogram\n' >"$LOGS/measures.tsv"
        tail -1 "$times" | awk -v date="$(date -Is)" -v step="$STEP" -v status="$status" \
            -v program="$(basename "$1")" \
            '{ printf "%s\t%s\t%s\t%.0f\t%.0f\t%.1f\t%s\n", date, step, status, $1, $2 + $3, $4 / 1048576, program }' \
            >>"$LOGS/measures.tsv"
    fi
    rm -f "$times"
    [[ $status -eq 0 ]] || die "$(basename "$1") stopped with status $status"
}

# download <url> <file> <md5, or nothing> <connections>: the file, whole, or nothing at its
# name. aria2c resumes from the `.part` beside it, and checks the checksum where there is one.
download() {
    local url=$1 file=$2 md5=$3 connections=$4
    [[ -e $file ]] && return 0
    mkdir -p "$(dirname "$file")"
    local options=(
        --dir="$(dirname "$file")" --out="$(basename "$file").part"
        --continue=true --allow-overwrite=true --auto-file-renaming=false
        --split="$connections" --max-connection-per-server="$connections" --min-split-size=64M
        --file-allocation=falloc --max-tries=20 --retry-wait=30
        --console-log-level=warn --show-console-readout=false --summary-interval=120
        --download-result=hide
    )
    [[ -n $md5 ]] && options+=(--checksum="md5=$md5")
    timed aria2c "${options[@]}" "$url"
    mv "$file.part" "$file"
}

stage_build() {
    STEP=build
    (cd "$TREE" && cargo build --release --locked -p arpentry-basemap -p arpentry-relief)
}

# The planet of the week, by its dated name, so that the file and its checksum are the same
# planet even when a new one is published halfway through the download.
fetch_planet() {
    local dir=$INPUTS/osm location name md5
    [[ -e $dir/planet.osm.pbf ]] && return 0
    location=$(curl -fsSI "$PLANET_URL" | awk 'tolower($1) == "location:" { print $2 }' | tr -d '\r')
    name=$(basename "$location")
    [[ $name =~ ^planet-[0-9]{6}\.osm\.pbf$ ]] ||
        die "$PLANET_URL leads to '$location', not to a dated planet"
    md5=$(curl -fsSL "${PLANET_URL%/*}/$name.md5" | awk '{ print $1 }')
    download "${PLANET_URL%/*}/$name" "$dir/$name" "$md5" 8
    ln -sfn "$name" "$dir/planet.osm.pbf"
}

fetch_water() {
    local name
    for name in water-polygons-split-3857 simplified-water-polygons-split-3857; do
        download "$WATER_URL/$name.zip" "$INPUTS/water/$name.zip" "" 4
        unzip -q -o "$INPUTS/water/$name.zip" -d "$INPUTS/water"
    done
}

# The ice of Antarctica, from the same site as the water polygons.
fetch_icesheet() {
    local name=antarctica-icesheet-polygons-3857
    download "$WATER_URL/$name.zip" "$INPUTS/icesheet/$name.zip" "" 4
    unzip -q -o "$INPUTS/icesheet/$name.zip" -d "$INPUTS/icesheet"
}

# Overture's themes over the planet, as Overture publishes them: every file of the types the
# import reads, each in a directory named `type=<type>` as it is in the bucket, which is
# where the import reads a file's type, since no column says it. Whole or not at all. Downloaded rather than read where they lie, since the import reads every row. From
# Europe the bucket gave a connection some 3 MB/s (measured 2026-11-20), so the files come
# forty-eight connections at a time. A download that stops goes on where it was. They are kept per release, so a build of the same release reuses them.
fetch_overture() {
    local dir=$INPUTS/overture/$OVERTURE_RELEASE/themes type prefix listing keys key
    [[ -e $dir ]] && return 0
    mkdir -p "$dir.part"
    for type in "${OVERTURE_TYPES[@]}"; do
        prefix=release/$OVERTURE_RELEASE/theme=${type%/*}/type=${type#*/}/
        # The bucket lists what a prefix holds, a thousand keys to an answer.
        listing=$(curl -fsSL "$OVERTURE_URL/?list-type=2&prefix=$prefix")
        [[ $listing != *'<IsTruncated>true<'* ]] ||
            die "more than a thousand files under $OVERTURE_URL/$prefix"
        keys=$(grep -o '<Key>[^<]*\.parquet</Key>' <<<"$listing" | sed 's/<[^>]*>//g') || true
        [[ -n $keys ]] || die "nothing under $OVERTURE_URL/$prefix: is the release still published?"
        # aria2c's list: a URL, and beneath it the name its file takes.
        while IFS= read -r key; do
            printf '%s\n  out=%s\n' "$OVERTURE_URL/$key" "type=${type#*/}/$(basename "$key")"
        done <<<"$keys"
    done >"$dir.urls"
    timed aria2c --input-file="$dir.urls" --dir="$dir.part" \
        --max-concurrent-downloads=24 --split=2 --max-connection-per-server=2 \
        --continue=true --allow-overwrite=true --auto-file-renaming=false \
        --file-allocation=falloc --max-tries=20 --retry-wait=30 \
        --console-log-level=warn --show-console-readout=false --summary-interval=120 \
        --download-result=hide
    rm -f "$dir.urls"
    mv "$dir.part" "$dir"
}

fetch_mapterhorn() {
    local md5
    [[ -e $INPUTS/mapterhorn/planet.pmtiles ]] && return 0
    md5=$(curl -fsSL "$MAPTERHORN_LIST" | python3 -c '
import json, sys
items = json.load(sys.stdin)["items"]
print(next(item["md5sum"] for item in items if item["name"] == "planet.pmtiles"))')
    download "$MAPTERHORN_URL" "$INPUTS/mapterhorn/planet.pmtiles" "$md5" 16
}

fetch_gebco() {
    [[ -e $INPUTS/gebco/gebco.pmtiles ]] && return 0
    download "$GEBCO_URL" "$INPUTS/gebco/GEBCO_2026.zip" "" 4
    unzip -q -o "$INPUTS/gebco/GEBCO_2026.zip" '*.nc' -d "$INPUTS/gebco"
}

# wikimedia <path> <prefix> <part>...: the files `<prefix>-<date>-<part>` of the newest run
# under <path> that holds every part, each checked against the run's checksum and linked in
# inputs/wikimedia as `<prefix>-<part>`. By their dated names, as the planet is, so that a
# file and its checksum are one run's, and the parts of one call are one run's too.
wikimedia() {
    local path=$1 prefix=$2 dir=$INPUTS/wikimedia part run sums missing=()
    shift 2
    for part in "$@"; do
        [[ -e $dir/$prefix-$part ]] || missing+=("$part")
    done
    [[ ${#missing[@]} -gt 0 ]] || return 0
    # A run lists a file's checksum once the file is whole, so a run still being written is
    # passed over for the one before it.
    while IFS= read -r run; do
        sums=$(curl -fsSL -A "$WIKIMEDIA_AGENT" "$WIKIMEDIA_URL/$path/$run/$prefix-$run-md5sums.txt") ||
            continue
        for part in "$@"; do
            [[ -n $(checksum "$prefix-$run-$part" <<<"$sums") ]] || continue 2
        done
        for part in "$@"; do
            download "$WIKIMEDIA_MIRROR/$path/$run/$prefix-$run-$part" "$dir/$prefix-$run-$part" \
                "$(checksum "$prefix-$run-$part" <<<"$sums")" 4
            ln -sfn "$prefix-$run-$part" "$dir/$prefix-$part"
        done
        return 0
    done < <(curl -fsSL -A "$WIKIMEDIA_AGENT" "$WIKIMEDIA_URL/$path/" |
        grep -oE 'href="[0-9]{8}/"' | grep -oE '[0-9]{8}' | sort -ru)
    die "no run under $WIKIMEDIA_URL/$path holds all of $prefix-<date>-{$(IFS=,; echo "$*")}"
}

# checksum <name>: the md5 of the file of this name in a list of `md5sum`'s lines.
checksum() {
    awk -v name="$1" '$2 == name { print $1 }'
}

# The four dumps the items are read from (docs/wikidata.md §5): every Wikidata item, every
# Commons file's structured data, and the two tables that file a page in a category, of one
# run, since the one names categories by the other's numbers. No stage but the
# items reads them, save the search, which has its landmarks from the first. They are the
# largest inputs after Mapterhorn's: put inputs/wikimedia on another disk, as a link, to keep
# them apart and keep them after a clean.
fetch_wikimedia() {
    wikimedia other/wikibase/wikidatawiki wikidata all.json.gz
    wikimedia other/wikibase/commonswiki commons mediainfo.json.gz
    wikimedia commonswiki commonswiki linktarget.sql.gz categorylinks.sql.gz
}

# What a flavor is not built from, it does not fetch: the planet is the OpenStreetMap
# flavor's, and Overture's themes the other's.
stage_fetch() {
    once fetch.water fetch_water
    once fetch.icesheet fetch_icesheet
    once fetch.mapterhorn fetch_mapterhorn
    once fetch.gebco fetch_gebco
    once fetch.wikimedia fetch_wikimedia
    if [[ $FLAVOR == overture ]]; then
        once fetch.overture fetch_overture
    else
        once fetch.planet fetch_planet
    fi
}

# The sea floor as the Java basemap's README builds it (reference/baremaps, basemap/README.md,
# "Building the archive"): reprojected to Web Mercator at the resolution of zoom 8 in tiles of
# 512 pixels, Terrarium-encoded into a pyramid, and converted to PMTiles. The grid states a
# WGS 84 ellipsoid and no EPSG code, so the source is named; and it advertises a nodata
# value it never uses, which is turned off.
stage_gebco() {
    local dir=$INPUTS/gebco grid
    [[ -e $dir/gebco.pmtiles ]] && { say "== gebco: $dir/gebco.pmtiles is there"; return 0; }
    grid=$(find "$dir" -name '*.nc' | head -1)
    [[ -n $grid ]] || die "no GEBCO grid in $dir: run the fetch stage"
    once gebco.warp timed gdalwarp -overwrite -s_srs EPSG:4326 -t_srs EPSG:3857 \
        -te -20037508.342789244 -20037508.342789244 20037508.342789244 20037508.342789244 \
        -ts 131072 131072 -r cubic -ot Int16 -srcnodata None -dstnodata None \
        -multi -wo NUM_THREADS=ALL_CPUS -wm 4096 \
        -co TILED=YES -co BLOCKXSIZE=512 -co BLOCKYSIZE=512 \
        -co COMPRESS=DEFLATE -co NUM_THREADS=ALL_CPUS -co BIGTIFF=YES \
        "$grid" "$dir/gebco-3857.tif"
    # Terrarium is (R * 65536 + G * 256 + B) / 256 - 32768: this encoder's own scheme at a
    # base of -32768 and an interval of a 256th. Its libraries warn a few times per tile
    # about what they will deprecate, which over 87,381 tiles buries the log.
    export PYTHONWARNINGS=ignore
    once gebco.encode timed rio rgbify -b -32768 -i 0.00390625 --format png \
        --min-z 0 --max-z 8 -j "$(nproc)" "$dir/gebco-3857.tif" "$dir/gebco.mbtiles"
    once gebco.archive convert_gebco "$dir"
}

convert_gebco() {
    # rio-rgbify writes its tiles without the index MBTiles are read by, and `pmtiles
    # convert` looks each tile up: 87,381 scans of a 10 GB table, some 40 minutes.
    "$TOOLS/venv/bin/python" -c '
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.execute("CREATE UNIQUE INDEX IF NOT EXISTS tile_index ON tiles (zoom_level, tile_column, tile_row)")
db.commit()' "$1/gebco.mbtiles"
    rm -f "$1/gebco.partial.pmtiles"
    timed pmtiles convert "$1/gebco.mbtiles" "$1/gebco.partial.pmtiles"
    mv "$1/gebco.partial.pmtiles" "$1/gebco.pmtiles"
}

stage_relief() {
    # The relief being traced as a job of its own is waited for, and found traced.
    job_detached "$TRACING" || flock "$STEPS/$TRACING.lock" true
    # An archive is written beside itself and renamed when whole; these are what an
    # interrupted one left.
    rm -f "$RELIEF"/tiles-* "$RELIEF"/archive-*
    once relief.bathymetry timed arpentry-relief --relief bathymetry \
        "$INPUTS/gebco/gebco.pmtiles" "$RELIEF/bathymetry.pmtiles"
    # The land is traced to the deepest zoom written, past the zoom 12 Mapterhorn's planet
    # stops at, from its pixels interpolated. The shading gains nothing by it, and the
    # contours everything: a level is traced at its own interval, 100 m at zoom 12 and 20 m
    # at 14, and a tile stretched from zoom 12 keeps zoom 12's, a line or two across a
    # screen of zoom 14.
    once relief.terrain timed arpentry-relief --max-zoom "$MAXZOOM" \
        "$INPUTS/mapterhorn/planet.pmtiles" "$RELIEF/terrain.pmtiles"
}

shapefile() {
    local dir=$1 name=$2 found
    found=$(find "$dir" -name "$name.shp")
    [[ -n $found && $(wc -l <<<"$found") -eq 1 ]] || die "not one $name.shp in $dir: run the fetch stage"
    printf '%s\n' "$found"
}

# Collections a stopped writer was building, which a writer that fails removes itself but
# one that is killed cannot: a generation's directory whose records are still unsorted, as a
# finished one's never are. Called before a stage that writes collections, when the lock
# says nothing else is writing, so every one of them is abandoned.
abandoned() {
    local directory
    find "$DATA" -mindepth 2 -maxdepth 2 -path "$DATA/.*/unsorted" -printf '%h\n' |
        while IFS= read -r directory; do
            say "removing $(basename "$directory"), left by a writer that was stopped"
            rm -rf "$directory"
        done
}

stage_import() {
    local water simplified icesheet
    water=$(shapefile "$INPUTS/water" water_polygons)
    simplified=$(shapefile "$INPUTS/water" simplified_water_polygons)
    icesheet=$(shapefile "$INPUTS/icesheet" icesheet_polygons)
    # The scratch of an import that was killed: the node locations, some 160 GB.
    rm -rf "$DATA"/.import-*
    abandoned
    once import.water timed arpentry-basemap import "$water" "$DATA"
    once import.water-simplified timed arpentry-basemap import "$simplified" "$DATA"
    once import.icesheet timed arpentry-basemap import "$icesheet" "$DATA"
    if [[ $FLAVOR == openstreetmap ]]; then
        once import.planet timed arpentry-basemap import "$INPUTS/osm/planet.osm.pbf" "$DATA"
        return 0
    fi
    once import.overture timed arpentry-basemap import \
        "$INPUTS/overture/$OVERTURE_RELEASE/themes" "$DATA" --overture
    # The canopy of whatever `scripts/canopy.sh` was asked to fetch into inputs/canopy, and of
    # nothing when it was not: the planet's is 24 TB, which no stage here fetches yet, and the
    # map draws its canopy layer from a collection that has to be there.
    mkdir -p "$INPUTS/canopy"
    once import.canopy timed arpentry-basemap import "$INPUTS/canopy" "$DATA" \
        --name canopy_height --at-least 3
}

stage_derive() {
    abandoned
    once derive derive_map
}

# The collections the map's tiles read, as its tileset names them, and what they are built
# from. Not the gazetteer's, which the program also has recipes for: search reads them, the
# tiles do not, and the search stage builds them once the map is out.
derive_map() {
    local collections
    mapfile -t collections < <(arpentry-basemap compile "$MAP" tileset | python3 -c '
import json, sys
layers = json.load(sys.stdin)["vector_layers"]
print("\n".join(sorted({query["from"] for layer in layers for query in layer["queries"]})))')
    [[ ${#collections[@]} -gt 0 ]] || die "the map's tileset reads no collection"
    say "the collections the map reads: ${collections[*]}"
    timed arpentry-basemap derive "$MAP" "$DATA" "${collections[@]}"
}

# The last step of an archive's stage is the one `archive_built` in common.sh knows it by.
stage_export() {
    rm -f "$OUT"/tiles-* "$OUT"/archive-*
    once export timed arpentry-basemap export "$MAP" "$DATA" "$TILES" \
        --maxzoom "$MAXZOOM" --mode custom
    once export.verify timed pmtiles verify "$TILES"
    pmtiles show "$TILES"
}

# The gazetteer of docs/search.md §5, after the map, which never waits on it. Two derives,
# so that each is measured apart: the candidates are a join on every core, looking up each
# named feature's municipality; the merge is a `whole` recipe, holding every candidate in
# memory at once.
stage_search() {
    # Overture publishes addresses as a type of their own, 450 million of them, which are
    # entries of the gazetteer beside the places: a collection of their own, since they are
    # merged with nothing.
    local addresses=()
    [[ $FLAVOR == overture ]] && addresses=(places.address)
    abandoned
    once search.candidates timed arpentry-basemap derive "$MAP" "$DATA" \
        places.point places.line places.area "${addresses[@]}"
    once search.places timed arpentry-basemap derive "$MAP" "$DATA" places
    # What the world knows by name, which the index looks for among the places: one pass over
    # the dump the items are read from.
    local dump=$INPUTS/wikimedia/wikidata-all.json.gz
    [[ -e $dump ]] || die "no Wikidata dump at $dump: run the fetch stage"
    once search.landmarks timed arpentry-basemap landmarks "$dump" "$DATA"
    # The archive is written to a temporary file beside it and renamed when whole; these are
    # what an interrupted one left.
    find "$OUT" -maxdepth 1 -name '.tmp*' -delete
    once search.index timed arpentry-basemap index "$DATA/places" \
        "${addresses[@]/#/$DATA/}" "$GAZETTEER" --landmarks "$DATA/landmarks"
}

# What a place's card shows from Wikidata and Commons (docs/wikidata.md), for the items the
# search stage's places link to: one pass over each dump, and nothing asked of any service. The
# languages are the program's own, the Swiss archive's.
stage_items() {
    local dir=$INPUTS/wikimedia dump
    [[ -e $DATA/places ]] || die "no places collection in $DATA: run the search stage"
    for dump in wikidata-all.json.gz commons-mediainfo.json.gz \
        commonswiki-linktarget.sql.gz commonswiki-categorylinks.sql.gz; do
        [[ -e $dir/$dump ]] || die "no $dump in $dir: run the fetch stage"
    done
    # As the gazetteer's, the archive is written beside itself under a temporary name.
    find "$OUT" -maxdepth 1 -name '.tmp*' -delete
    once items timed arpentry-basemap wikidata "$DATA/places" "$ITEMS" \
        --wikidata "$dir/wikidata-all.json.gz" --commons "$dir/commons-mediainfo.json.gz" \
        --link-targets "$dir/commonswiki-linktarget.sql.gz" \
        --category-links "$dir/commonswiki-categorylinks.sql.gz"
    du -h "$ITEMS"
}

# The roads of the planet as an archive a route reads a few blocks of (docs/routing.md),
# from the planet's file itself rather than the collections, and laid on the elevation the
# land's relief is traced from. One program imports the graph, orders and contracts it,
# then customizes and writes a profile, holding all of it in memory: 26 GB for Germany, the
# largest it had built when this stage was written.
#
# For a car alone. The program builds a bike's and a walker's archive too, each larger than
# the car's -- 91 and 103 GB of the planet against 63 -- and the routes Worker serves the
# car's only (`PROFILE` in crates/arpentry-worker/src/route.rs), since each is that much
# more to keep in the bucket. Another profile is built again by naming it in `--profiles`
# below, and uploaded once the Worker serves it and `archive_files` in common.sh lists it.
stage_routing() {
    [[ -e $(roads) && -e $INPUTS/mapterhorn/planet.pmtiles ]] ||
        die "no roads or no elevation in $INPUTS: run the fetch stage"
    once routing build_routing
    du -h "$ROUTING"/*.routing
}

# What the routes are built from: the planet's file, or Overture's segments, which name the
# junctions they meet at, so that no other type is read.
roads() {
    if [[ $FLAVOR == overture ]]; then
        printf '%s\n' "$INPUTS/overture/$OVERTURE_RELEASE/themes/type=segment"
    else
        printf '%s\n' "$INPUTS/osm/planet.osm.pbf"
    fi
}

# The program writes an archive in place, so it is written beside where it belongs and
# moved there: what is in out/routing is whole, and one build's.
build_routing() {
    local overture=()
    [[ $FLAVOR == overture ]] && overture=(--overture)
    rm -rf "$ROUTING.partial"
    timed arpentry-basemap route build "$(roads)" "$ROUTING.partial" "${overture[@]}" \
        --profiles car --elevation "$INPUTS/mapterhorn/planet.pmtiles" --check "$ROUTING_CHECK"
    rm -rf "$ROUTING"
    mv "$ROUTING.partial" "$ROUTING"
}

# The document names its relief relative to itself, as `../data/terrain.pmtiles`: a link
# beside it to the flavor's data directory is how the export finds it, as on a laptop, and
# links there to the two archives of the relief, which is traced once for both flavors. A
# build from before the relief had a directory of its own traced them into <root>/data:
# they are moved, not traced again, and a link is left where they were.
link_data() {
    local link=$TREE/crates/arpentry-basemap/data archive before
    [[ -L $link || ! -e $link ]] || die "$link is not a link; move it out of the way"
    ln -sfn "$DATA" "$link"
    for archive in terrain.pmtiles bathymetry.pmtiles; do
        before=$ROOT/data/$archive
        if [[ -f $before && ! -L $before && ! -e $RELIEF/$archive ]]; then
            mv "$before" "$RELIEF/$archive"
            ln -s "$RELIEF/$archive" "$before"
        fi
        ln -sfn "$RELIEF/$archive" "$DATA/$archive"
    done
}

# The tracer rewrites one line per tile with a carriage return, 22 million times for the
# terrain: kept once a percent, the log stays a log. Each line is passed on as it comes, or a
# stage that says little would show nothing for hours: tr is told to flush every line, and
# mawk, Debian's awk, to read its input as it arrives rather than a block at a time.
progress() {
    local awk=(awk)
    command -v mawk >/dev/null && awk=(mawk -W interactive)
    # The program is awk's, its $ fields awk's to expand.
    # shellcheck disable=SC2016
    stdbuf -oL tr '\r' '\n' | "${awk[@]}" '
        BEGIN { last = -1 }
        /^traced [0-9]+ of [0-9]+ tiles$/ {
            percent = int($2 * 100 / $4)
            if (percent == last) next
            last = percent
        }
        { print; fflush() }'
}

summary() {
    say ""
    if [[ -e $LOGS/measures.tsv ]]; then
        awk -F'\t' '{ printf "%-26s %-7s %9s %10s %12s  %s\n", $2, $3, $4, $5, $6, $7 }' \
            "$LOGS/measures.tsv"
        say ""
    fi
    local archive file built=false
    for archive in "${ARCHIVES[@]}"; do
        archive_built "$archive" || continue
        built=true
        while IFS= read -r file; do
            if [[ -e $file ]]; then
                say "built: $file, $(du -h "$file" | cut -f1)"
            fi
        done < <(archive_files "$archive")
    done
    [[ $built == false ]] || say "to put them in the bucket: $TREE/scripts/planet/upload.sh"
}

# forget <stage>: removes the marks of a stage and of every stage built from its work, at
# any remove, so that they run again. What is built from a download or from the relief is
# built from it in both flavors, so past a stage whose marks are every flavor's, the marks
# go in every flavor's directory: a relief traced again leaves neither flavor's export
# standing.
forget() {
    local stage=$1 every=${2:-false} other marks state
    marks=$(dirname "$(mark "$stage")")
    if [[ $marks == "$STEPS" ]]; then
        every=true
        rm -f "$marks/$stage.done" "$marks/$stage".*.done
    elif [[ $every == true ]]; then
        for state in "$ROOT/state" "$ROOT/overture/state"; do
            rm -f "$state/$stage.done" "$state/$stage".*.done
        done
    else
        rm -f "$marks/$stage.done" "$marks/$stage".*.done
    fi
    # Every stage there is, whichever the flavor: the other flavor's may be built from this.
    for other in build fetch gebco relief import derive export search items routing; do
        [[ " ${BUILT_FROM[$other]:-} " != *" $stage "* ]] || forget "$other" "$every"
    done
}

main() {
    local from='' selected=() stage status arguments=("$@") stopping=false
    while [[ $# -gt 0 ]]; do
        case $1 in
            --from) [[ $# -ge 2 ]] || usage; from=$2; shift 2 ;;
            --stop) stopping=true; shift ;;
            -h|--help) usage ;;
            -*) die "unknown option '$1'" ;;
            *) selected+=("$1"); shift ;;
        esac
    done
    for stage in ${from:+"$from"} "${selected[@]}"; do
        is_stage "$stage" || die "no stage '$stage'; the stages are ${STAGES[*]}"
    done
    [[ ${#selected[@]} -gt 0 ]] || selected=("${STAGES[@]}")

    load_record || die "setup.sh has not been run on this server"
    paths
    require_mounted
    [[ $(id -un) == "$OWNER" ]] || die "run it as $OWNER, who owns $ROOT"
    if [[ $stopping == true ]]; then
        if job_stop run 'the build'; then
            say "run.sh starts it again at the step it was on"
        fi
        job_stop "$TRACING" 'the tracing of the relief' || true
        return 0
    fi
    # The relief asked for alone is a job of its own, beside the build: it reads the
    # elevation and writes two archives, holds a few GB, and at the depth the land is traced
    # to it takes longer than everything else together. A build that reaches its relief
    # stage while this runs waits for it there.
    local job=run what='the build'
    if [[ -z $from && ${selected[*]} == relief ]]; then
        job=$TRACING what='the tracing of the relief'
    fi
    if ! job_detached "$job"; then
        job_start "$job" "$what" ${arguments[@]+"${arguments[@]}"}
        return
    fi

    # From here on, this is the job itself.
    job_begin "$job"
    say "" && say "==== $what of the $FLAVOR flavor starts, $(date -Is)${arguments[*]:+: ${arguments[*]}}"
    mkdir -p "$RELIEF" "$DATA" "$OUT" "$BUILD/state"
    # What a stopped program left in the temporary directory, such as the 5 GB a conversion
    # writes before its archive. Not the other job's measure of the program it is running.
    find "$TMP" -mindepth 1 ! -name 'time.*' -delete
    # The derive maps many collections at once, and each recipe opens its inputs.
    ulimit -n "$(ulimit -Hn)" 2>/dev/null || true
    link_data

    [[ -z $from ]] || forget "$from"

    for stage in "${selected[@]}"; do
        say "" && say "=== $stage, $(date -Is), log in $LOGS/$stage.log"
        set +e
        ( set -e; "stage_$stage" ) 2>&1 | progress | tee -a "$LOGS/$stage.log"
        status=${PIPESTATUS[0]}
        set -e
        [[ $status -eq 0 ]] || die "the $stage stage stopped; its log is $LOGS/$stage.log"
    done
    summary
}

# Read whole before it runs, so that a push replacing this file midway changes nothing.
main "$@"
exit
