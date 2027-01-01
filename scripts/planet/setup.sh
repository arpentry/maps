#!/usr/bin/env bash
#
# Prepares a Debian server to build the archives of the planet (docs/planet.md): the packages
# the build needs, a directory on fast disks to build in, and, under it, Rust, the PMTiles
# command line and the tiler the sea floor's elevation is encoded with.
#
#     scripts/planet/setup.sh                                       # in /srv/arpentry
#     scripts/planet/setup.sh --root /data/arpentry                 # on a disk already mounted
#     scripts/planet/setup.sh --raid /dev/nvme1n1 /dev/nvme2n1      # two blank disks as one
#     scripts/planet/setup.sh --swap 512G                           # and room past the memory
#
# Run it as the user who will run the build; it asks sudo for what needs root. Every change
# it makes outside the build's directory is written down in /var/lib/arpentry-planet as it
# is made, and `clean.sh` undoes exactly those. Running it again finishes what a first run
# left undone, and after a reboot mounts the array and turns the swap on again, since
# neither is written into /etc/fstab: a build is temporary, and a boot must never wait on it.
#
# `--raid` puts the two disks into one striped array (RAID 0) with an XFS filesystem, mounted
# at the root: twice the room and twice the bandwidth of either disk, and no redundancy,
# which a build that can be run again does not need. It erases both disks, so it refuses any
# disk that holds a partition, a filesystem, an array or anything else `wipefs` recognizes,
# and asks before it begins. Where the system is installed across both disks, as a mirror,
# leave it out and build in a directory of the filesystem they already carry.

set -euo pipefail
# shellcheck source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

readonly PMTILES_VERSION=1.31.2
readonly RGBIFY_VERSION=0.4.0
readonly PACKAGES=(
    build-essential pkg-config curl ca-certificates # the build
    aria2 unzip                                     # the downloads
    gdal-bin python3 python3-venv                   # the sea floor's elevation
    time                                            # measuring the stages
    rclone                                          # scripts/upload.sh
)
readonly RAID_PACKAGES=(mdadm xfsprogs)
# What a planet build wants on disk and in memory, with room to spare: the first one's
# directory held about 1.8 TB once it was done, its swap file included, and more while it
# ran; its derive had 497 GB resident, most of it the collections it maps. Warnings, not
# limits.
readonly DISK_WANTED=$((3 * 1000 ** 4))
readonly MEMORY_WANTED_GB=384

usage() {
    cat >&2 <<'EOF'
usage: setup.sh [--root <dir>] [--raid <disk> <disk>] [--swap <size>] [--yes]

  --root   where the build lives (default /srv/arpentry); fixed by the first run
  --raid   two blank disks to erase and stripe into one filesystem, mounted at the root
  --swap   a swap file of this size under the root, such as 512G
  --yes    do not ask before erasing the disks
EOF
    exit 2
}

root_arg='' raid=() swap='' assume_yes=false DISKS=()
while [[ $# -gt 0 ]]; do
    case $1 in
        --root) [[ $# -ge 2 ]] || usage; root_arg=$2; shift 2 ;;
        --raid) [[ $# -ge 3 ]] || usage; raid=("$2" "$3"); shift 3 ;;
        --swap) [[ $# -ge 2 ]] || usage; swap=$2; shift 2 ;;
        --yes|-y) assume_yes=true; shift ;;
        -h|--help) usage ;;
        *) die "unknown argument '$1'" ;;
    esac
done

confirm() {
    [[ $assume_yes == true ]] && return
    local answer
    { read -r -p "$1 Type yes to go on: " answer </dev/tty; } 2>/dev/null ||
        die "no terminal to ask on; pass --yes"
    [[ $answer == yes ]] || die "left alone"
}

preflight() {
    [[ -r /etc/debian_version ]] || die "this is written for Debian, and /etc/debian_version is missing"
    case $(uname -m) in
        x86_64) PMTILES_ARCH=x86_64 ;;
        aarch64) PMTILES_ARCH=arm64 ;;
        *) die "no build of the PMTiles command line for $(uname -m)" ;;
    esac
    if [[ $EUID -eq 0 && -n ${SUDO_USER:-} ]]; then
        die "run it as $SUDO_USER, without sudo: it asks for root where it needs it, and the build belongs to the user"
    fi
    [[ $EUID -eq 0 ]] || command -v sudo >/dev/null || die "sudo is not installed; run it as root instead"
    [[ -f $TREE/rust-toolchain.toml && -f $TREE/crates/arpentry-basemap/map/map.js ]] ||
        die "$TREE is not the arpentry-maps tree"
}

# The first run fixes the root and the owner; later runs read them back.
begin() {
    as_root mkdir -p "$STATE_DIR"
    if load_record; then
        [[ -z $root_arg || $root_arg == "$ROOT" ]] ||
            die "the build is already set up in $ROOT; clean.sh first to move it"
        return
    fi
    ROOT=${root_arg:-/srv/arpentry}
    ROOT=${ROOT%/}
    [[ $ROOT == /?* ]] || die "--root must be an absolute path other than /"
    OWNER=$(id -un)
    ROOT_EXISTED=no
    if [[ -e $ROOT ]]; then
        [[ -d $ROOT ]] || die "$ROOT is not a directory"
        [[ -z $(ls -A "$ROOT") ]] || die "$ROOT holds files already; give an empty or a new directory"
        ROOT_EXISTED=yes
    fi
    installed_packages | as_root tee "$PACKAGES_BEFORE" >/dev/null
    record ROOT "$ROOT"
    record OWNER "$OWNER"
    record ROOT_EXISTED "$ROOT_EXISTED"
}

install_packages() {
    local wanted=("${PACKAGES[@]}") missing=() package
    [[ ${#raid[@]} -gt 0 || -n $RAID_MEMBERS ]] && wanted+=("${RAID_PACKAGES[@]}")
    for package in "${wanted[@]}"; do
        dpkg-query -W -f='${db:Status-Abbrev}' "$package" 2>/dev/null | grep -q '^ii' ||
            missing+=("$package")
    done
    [[ ${#missing[@]} -eq 0 ]] && return
    say "installing ${missing[*]}"
    as_root apt-get update -qq
    # Recommends left out: mdadm's alone would bring a mail server.
    as_root env DEBIAN_FRONTEND=noninteractive \
        apt-get install -y -qq --no-install-recommends "${missing[@]}"
}

# The by-id name of a disk, which a reboot does not renumber as it may /dev/nvme1n1.
stable_name() {
    local disk link
    disk=$(readlink -f "$1")
    for link in /dev/disk/by-id/*; do
        [[ $link == *-part* || $link == */nvme-eui.* || $link == */wwn-* ]] && continue
        [[ $(readlink -f "$link") == "$disk" ]] && { printf '%s\n' "$link"; return; }
    done
    printf '%s\n' "$disk"
}

check_blank() {
    local disk=$1
    [[ -b $disk ]] || die "$disk is not a block device"
    [[ $(lsblk -dno TYPE "$disk") == disk ]] || die "$disk is not a whole disk"
    # A partition, an array the disk belongs to, or a volume on it is a line beneath it.
    [[ $(lsblk -no NAME "$disk" | wc -l) -eq 1 ]] ||
        die "$disk is in use: $(lsblk -o NAME,TYPE,FSTYPE,MOUNTPOINTS "$disk" | tail -n +2 | tr -s ' ' | paste -sd ';')"
    [[ -z $(as_root wipefs --noheadings "$disk") ]] ||
        die "$disk carries $(as_root wipefs --noheadings --output TYPE "$disk" | paste -sd ,); erase it yourself if it is not needed"
}

# The disks `--raid` names, checked and agreed to before anything is installed or written
# down, so that a refusal leaves the server as it was.
check_disks() {
    [[ ${#raid[@]} -eq 2 ]] || return 0
    local target=${root_arg:-/srv/arpentry}
    if load_record; then
        [[ -n $RAID_MEMBERS ]] ||
            die "the build is already set up in $ROOT without an array; clean.sh first"
        raid=()
        return 0
    fi
    DISKS=("$(readlink -f "${raid[0]}")" "$(readlink -f "${raid[1]}")")
    [[ ${DISKS[0]} != "${DISKS[1]}" ]] || die "--raid needs two different disks"
    check_blank "${DISKS[0]}"
    check_blank "${DISKS[1]}"
    [[ ! -e $ARRAY ]] || die "$ARRAY exists already"
    lsblk -o NAME,SIZE,MODEL,SERIAL "${DISKS[@]}"
    confirm "This erases ${DISKS[0]} and ${DISKS[1]} and stripes them into one filesystem at $target."
}

setup_array() {
    if [[ -n $RAID_MEMBERS ]]; then
        mountpoint -q "$ROOT" && return
        say "mounting the array at $ROOT"
        local members
        read -r -a members <<<"$RAID_MEMBERS"
        [[ -e $ARRAY ]] || as_root mdadm --assemble "$ARRAY" "${members[@]}"
        as_root mkdir -p "$ROOT"
        as_root mount -o noatime "$ARRAY" "$ROOT"
        return
    fi
    [[ ${#DISKS[@]} -eq 2 ]] || return 0
    as_root mdadm --create "$ARRAY" --level=0 --raid-devices=2 --name=arpentry --run "${DISKS[@]}"
    as_root udevadm settle 2>/dev/null || true
    RAID_MEMBERS="$(stable_name "${DISKS[0]}") $(stable_name "${DISKS[1]}")"
    record RAID_MEMBERS "$RAID_MEMBERS"
    # The array is new and this script's, so -f only overrides what a disk held before.
    as_root mkfs.xfs -f -q -L arpentry "$ARRAY"
    as_root mkdir -p "$ROOT"
    as_root mount -o noatime "$ARRAY" "$ROOT"
}

make_root() {
    as_root mkdir -p "$ROOT"
    as_root chown "$OWNER": "$ROOT"
    touch "$ROOT/$MARKER"
    mkdir -p "$TOOLCHAIN" "$TOOLS/bin" "$INPUTS" "$DATA" "$OUT" "$LOGS" "$STEPS" "$TMP"
}

setup_swap() {
    if [[ -z $SWAPFILE ]]; then
        [[ -n $swap ]] || return 0
        SWAP_MEBIBYTES=$(( $(numfmt --from=iec "$swap") / 1024 / 1024 ))
        [[ $SWAP_MEBIBYTES -gt 0 ]] || die "--swap $swap is no size"
        SWAPFILE=$ROOT/swapfile
        record SWAPFILE "$SWAPFILE"
        record SWAP_MEBIBYTES "$SWAP_MEBIBYTES"
    fi
    swapping "$SWAPFILE" && return
    # Written whole by an earlier run, it is only turned on again, as after a reboot. Cut off
    # while it was written, it is not swap yet, and is written again.
    as_root swapon "$SWAPFILE" 2>/dev/null && return
    say "writing a swap file of $(numfmt --to=iec $((SWAP_MEBIBYTES * 1024 * 1024)))B"
    # Written out rather than allocated: a swap file may have no holes, and not every
    # filesystem's allocation counts as written.
    as_root dd if=/dev/zero of="$SWAPFILE" bs=1M count="$SWAP_MEBIBYTES" status=progress
    as_root chmod 600 "$SWAPFILE"
    as_root mkswap "$SWAPFILE" >/dev/null
    as_root swapon "$SWAPFILE"
}

install_rust() {
    if [[ ! -x $CARGO_HOME/bin/rustup ]]; then
        say "installing rustup in $TOOLCHAIN"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
            sh -s -- -y --quiet --no-modify-path --profile minimal --default-toolchain none
    fi
    # Any cargo run in the tree installs the compiler rust-toolchain.toml pins.
    (cd "$TREE" && cargo --version)
}

install_pmtiles() {
    if [[ -x $TOOLS/bin/pmtiles ]] && pmtiles version 2>/dev/null | grep -q "$PMTILES_VERSION"; then
        return
    fi
    say "installing pmtiles $PMTILES_VERSION"
    curl -fsSL "https://github.com/protomaps/go-pmtiles/releases/download/v$PMTILES_VERSION/go-pmtiles_${PMTILES_VERSION}_Linux_${PMTILES_ARCH}.tar.gz" |
        tar -xzf - -C "$TOOLS/bin" pmtiles
}

# rio-rgbify writes the sea floor's elevation as Terrarium tiles, as the Java basemap's
# README builds its archive. Its 0.4.0 asks PROJ to transform bounds with no densifying
# points, which a current PROJ refuses, so the call is given two, as that README says.
install_rgbify() {
    local python=$TOOLS/venv/bin/python module
    if [[ ! -x $python ]]; then
        python3 -m venv "$TOOLS/venv"
    fi
    if ! "$python" -c 'import rio_rgbify' 2>/dev/null; then
        say "installing rio-rgbify $RGBIFY_VERSION"
        "$TOOLS/venv/bin/pip" install --quiet --disable-pip-version-check "rio-rgbify==$RGBIFY_VERSION"
    fi
    module=$("$python" -c 'import rio_rgbify.mbtiler as m; print(m.__file__)')
    sed -i 's/densify_pts=0/densify_pts=2/' "$module"
    # The patch keeps the file's size, and when it lands within the second pip wrote the
    # file, its time as well: Python would go on running the bytecode pip compiled from the
    # unpatched file. So that is deleted, and what runs is checked, not what is written.
    rm -f "$(dirname "$module")"/__pycache__/mbtiler.*.pyc
    "$python" -c 'import rio_rgbify.mbtiler as m; assert 2 in m._make_tiles.__code__.co_consts' ||
        die "could not patch $module"
    rio rgbify --help >/dev/null
}

report() {
    local cores memory_gb available
    cores=$(nproc)
    memory_gb=$(awk '/^MemTotal:/ { printf "%d", $2 / 1024 / 1024 }' /proc/meminfo)
    available=$(df --output=avail -B1 "$ROOT" | tail -1)
    say ""
    say "ready: $ROOT, $cores cores, $memory_gb GB of memory, $(numfmt --to=si "$available")B free"
    [[ -n $SWAPFILE ]] && say "swap: $SWAPFILE, $(numfmt --to=iec "$(stat -c %s "$SWAPFILE")")B"
    if [[ $available -lt $DISK_WANTED ]]; then
        say "warning: the build is expected to need about $(numfmt --to=si "$DISK_WANTED")B at its peak"
    fi
    if [[ $memory_gb -lt $MEMORY_WANTED_GB && -z $SWAPFILE ]]; then
        say "warning: the derive may want several hundred GB of memory; --swap gives it room on the disks"
    fi
    say ""
    say "next: $TREE/scripts/planet/run.sh"
}

preflight
check_disks
begin
install_packages
setup_array
paths
make_root
setup_swap
install_rust
install_pmtiles
install_rgbify
report
