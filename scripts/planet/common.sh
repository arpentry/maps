# What the planet scripts share: where the build lives and what it writes, how a command is
# run as root, how a script goes on in the background, and the record of what `setup.sh`
# changed on the server, which the others read rather than being told again. Sourced, never
# run.
#
# The record is a file of shell assignments, root's, outside the build's directory: it must
# outlive a reboot that leaves the array unmounted, and `clean.sh` reads it to undo exactly
# what was done and nothing else.

# What is set here is read by the scripts that source it.
# shellcheck disable=SC2034

TREE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly TREE
readonly STATE_DIR=/var/lib/arpentry-planet
readonly RECORD="$STATE_DIR/setup.env"
readonly PACKAGES_BEFORE="$STATE_DIR/packages.before"
# A file at the root of the build's directory, so that nothing deletes a directory it did
# not make.
readonly MARKER=.arpentry-planet
# The array, by the name `mdadm` gives it; the kernel's number for it may change at a reboot.
readonly ARRAY=/dev/md/arpentry

die() { printf '%s: %s\n' "$(basename "$0")" "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }

as_root() {
    if [[ $EUID -eq 0 ]]; then
        "$@"
    else
        sudo "$@"
    fi
}

# Appends one assignment to the record, so that a setup that stops halfway is still undone
# in full by `clean.sh`.
record() {
    printf '%s=%q\n' "$1" "$2" | as_root tee -a "$RECORD" >/dev/null
}

# The record's assignments, or nothing where setup never ran: ROOT, OWNER, ROOT_EXISTED,
# RAID_MEMBERS, SWAPFILE, SWAP_MEBIBYTES.
load_record() {
    ROOT='' OWNER='' ROOT_EXISTED='' RAID_MEMBERS='' SWAPFILE='' SWAP_MEBIBYTES=''
    [[ -r $RECORD ]] || return 1
    # shellcheck source=/dev/null
    source "$RECORD"
}

# The flavor the map is built in (`crates/arpentry-basemap/map/flavor.js`), which the programs
# read from the same variable: `openstreetmap` unless it says `overture`.
readonly FLAVOR=${ARPENTRY_FLAVOR:-openstreetmap}
export ARPENTRY_FLAVOR=$FLAVOR

# Where everything is, under the root the record names. Nothing the build writes is
# anywhere else, so deleting the root deletes the build.
#
# The downloads and the relief are the same whatever the map is drawn from, and are there
# once. The collections and the archives are a flavor's: the recipes write both flavors'
# under the same names, so each flavor has a directory of its own for them and for the marks
# of the steps that wrote them. The OpenStreetMap flavor's is the root itself, where its
# build was before there were two.
paths() {
    case $FLAVOR in
        openstreetmap) BUILD=$ROOT ;;
        overture) BUILD=$ROOT/overture ;;
        *) die "no flavor '$FLAVOR': ARPENTRY_FLAVOR is openstreetmap or overture" ;;
    esac
    TOOLCHAIN=$ROOT/toolchain
    TOOLS=$ROOT/tools
    INPUTS=$ROOT/inputs
    RELIEF=$ROOT/relief
    DATA=$BUILD/data
    OUT=$BUILD/out
    LOGS=$ROOT/logs
    STEPS=$ROOT/state
    TMP=$ROOT/tmp

    # What the build is for: the archives the Workers read. The routing's is a directory,
    # which the program writes an archive per profile into: the car's alone (see
    # `build_routing` in `run.sh`).
    TILES=$OUT/planet.pmtiles
    GAZETTEER=$OUT/planet.gazetteer
    ITEMS=$OUT/planet.items
    ROUTING=$OUT/routing

    export RUSTUP_HOME=$TOOLCHAIN/rustup
    export CARGO_HOME=$TOOLCHAIN/cargo
    export CARGO_TARGET_DIR=$ROOT/target
    export TMPDIR=$TMP
    export PIP_NO_CACHE_DIR=1
    export PATH=$CARGO_HOME/bin:$TOOLS/bin:$TOOLS/venv/bin:$CARGO_TARGET_DIR/release:$PATH
}

# The archives by name, in the order they are uploaded: the items before the gazetteer whose
# cards show them, and the small before the large, so that a token R2 refuses is known
# within seconds rather than after the tiles.
readonly ARCHIVES=(items search tiles routing)

# archive_files <archive>: its files, one per line.
archive_files() {
    case $1 in
        tiles) printf '%s\n' "$TILES" ;;
        search) printf '%s\n' "$GAZETTEER" ;;
        items) printf '%s\n' "$ITEMS" ;;
        routing) printf '%s\n' "$ROUTING/car.routing" ;;
        *) die "no archive '$1'; the archives are ${ARCHIVES[*]}" ;;
    esac
}

# mark <step>: the file that says a step of `run.sh` succeeded. A step is named after its
# stage, `<stage>` or `<stage>.<what>`. What the downloads and the relief's stages wrote is
# every flavor's, so their marks are too; the marks of the others are with what they wrote,
# in the flavor's directory.
mark() {
    case ${1%%.*} in
        fetch|gebco|relief) printf '%s\n' "$STEPS/$1.done" ;;
        *) printf '%s\n' "$BUILD/state/$1.done" ;;
    esac
}

# archive_built <archive>: whether it is whole and the newest. It is while the mark of the
# step of `run.sh` that ends it is there: the step writes the mark once the archive is whole,
# and `run.sh --from` removes it before it builds the archive again.
archive_built() {
    local mark
    case $1 in
        tiles) mark=export.verify ;;
        search) mark=search.index ;;
        items) mark=items ;;
        routing) mark=routing ;;
        *) die "no archive '$1'; the archives are ${ARCHIVES[*]}" ;;
    esac
    [[ -e $(mark "$mark") ]]
}

# A job is one of these scripts run again in the background, in a session of its own under
# nohup: it has no terminal for a Ctrl-C to come from, nohup lets it outlive the connection,
# and as a background job of a script it ignores SIGINT, as every program it starts then
# does. There are two, the build (`run`) and the upload (`upload`), each with a lock it holds
# while it runs, the process id it wrote, and a log: state/<job>.lock, state/<job>.pid and
# logs/<job>.log. The functions take the job's name and what to call it, as `the build`.

# Whether this process is the job, rather than the command that starts or follows it.
job_detached() {
    [[ ${ARPENTRY_PLANET_JOB:-} == "$1" ]]
}

# Whether the job is running: it holds the lock, and so does every program it started,
# which inherit it, until the last of them is gone.
job_running() {
    ! flock -n "$STEPS/$1.lock" true
}

# job_start <job> <what> [<argument>...]: starts the calling script again in the background
# with these arguments, unless the job is running already, and follows its log until it
# ends. What is in the environment goes with it, a token included.
job_start() {
    local job=$1 what=$2 script log pidfile child pid
    shift 2
    script=$(basename "$0")
    log=$LOGS/$job.log
    pidfile=$STEPS/$job.pid
    # Found running, its last lines say where it is; started, it is followed from its first.
    local window=(-n 40)
    if job_running "$job"; then
        say "$what is running already; following it"
        [[ $# -eq 0 ]] || say "(not applied: $*; $script --stop first)"
    else
        rm -f "$pidfile"
        window=(-c "+$(( $(stat -c %s "$log" 2>/dev/null || echo 0) + 1 ))")
        ARPENTRY_PLANET_JOB=$job setsid nohup "$TREE/scripts/planet/$script" "$@" \
            >>"$log" 2>&1 </dev/null &
        # The job writes its process id once it holds the lock; a child gone before that
        # did not start.
        child=$!
        for _ in {1..100}; do
            [[ -s $pidfile ]] && break
            kill -0 "$child" 2>/dev/null || break
            sleep 0.1
        done
        if [[ ! -s $pidfile ]]; then
            tail -n 5 "$log" >&2
            die "$what did not start"
        fi
        say "$what runs in the background and goes on when this ends"
    fi
    say "following $log: Ctrl-C stops the following; $script --stop stops $what"
    say ""
    pid=$(cat "$pidfile" 2>/dev/null || true)
    tail "${window[@]}" ${pid:+--pid="$pid"} -F "$log"
    say ""
    say "$what has ended"
}

# job_begin <job>: the job's first step, once it is in the background: it takes the lock
# and writes down its process id, which is its session's and its process group's.
job_begin() {
    exec 9>"$STEPS/$1.lock"
    flock -n 9 || die "another $(basename "$0") is running"
    printf '%s\n' "$$" >"$STEPS/$1.pid"
}

# job_stop <job> <what>: stops the job and every program it started: they are one process
# group, the session's. Fails where there was nothing to stop.
job_stop() {
    local job=$1 what=$2 pid
    job_running "$job" || { say "$what is not running"; return 1; }
    pid=$(cat "$STEPS/$job.pid")
    say "stopping $what"
    kill -TERM -- "-$pid" 2>/dev/null || true
    for _ in {1..60}; do
        job_running "$job" || break
        sleep 1
    done
    if job_running "$job"; then
        say "still running after a minute; killing it"
        kill -KILL -- "-$pid" 2>/dev/null || true
    fi
    say "stopped"
}

# What is installed, by name: before the first setup, and again at the clean, so that the
# clean removes what the build added and nothing more.
installed_packages() {
    dpkg-query -W -f='${db:Status-Abbrev} ${Package}\n' | awk '$1 == "ii" { print $2 }' | LC_ALL=C sort -u
}

# Whether a file is swap in use: read from /proc/swaps, because `swapon` is in /usr/sbin,
# which a user's PATH on Debian leaves out.
swapping() {
    awk 'NR > 1 { print $1 }' /proc/swaps | grep -qxF "$1"
}

# With an array, the root is its mount point; writing there while it is unmounted would
# fill the system's own disk instead.
require_mounted() {
    if [[ -n $RAID_MEMBERS ]] && ! mountpoint -q "$ROOT"; then
        die "$ROOT is not mounted; run setup.sh again to assemble and mount the array"
    fi
}
