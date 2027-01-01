#!/usr/bin/env bash
#
# Undoes what `setup.sh` and `run.sh` did on the server, once the archives are uploaded
# (docs/planet.md):
#
#     scripts/planet/clean.sh              # says what it will remove, and asks
#     scripts/planet/clean.sh --keep-tree  # and leaves this tree where it is
#
# It reads what setup wrote down in /var/lib/arpentry-planet and removes that and nothing
# else: the swap file; the build's directory, with the inputs, the collections, the toolchain
# and the archives; the array and its filesystem, leaving the two disks blank, as setup
# required them; the packages installed since setup first ran; this tree; and the record.
#
# A package is removed only if it was not installed before setup first ran, and only if
# removing them all takes nothing else with it: should something installed since depend on
# one (an upgrade that pulled in a library apt had also just installed, say), the packages
# are all left, and listed, for apt to be told by hand.

set -euo pipefail
# shellcheck source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage() {
    cat >&2 <<'EOF'
usage: clean.sh [--keep-tree] [--yes]

  --keep-tree   leave the tree this script is in
  --yes         do not ask
EOF
    exit 2
}

# The disks the array was made of, as they are named now.
members() {
    local member
    for member in $RAID_MEMBERS; do
        readlink -f "$member"
    done
}

# Packages installed since setup first ran, which can go without taking anything else.
added_packages() {
    [[ -r $PACKAGES_BEFORE ]] || return 0
    LC_ALL=C comm -13 "$PACKAGES_BEFORE" <(installed_packages)
}

# What apt would remove besides the packages it is asked to, by name, without arch.
collateral() {
    LC_ALL=C comm -23 \
        <(apt-get -s purge "$@" 2>/dev/null | awk '$1 == "Purg" || $1 == "Remv" { sub(/:.*/, "", $2); print $2 }' | LC_ALL=C sort -u) \
        <(printf '%s\n' "$@" | LC_ALL=C sort -u)
}

main() {
    local keep_tree=false assume_yes=false packages=() extra='' answer member holder
    local job archive file
    while [[ $# -gt 0 ]]; do
        case $1 in
            --keep-tree) keep_tree=true; shift ;;
            --yes|-y) assume_yes=true; shift ;;
            -h|--help) usage ;;
            *) die "unknown argument '$1'" ;;
        esac
    done
    load_record || die "nothing to clean: $RECORD is missing"
    paths
    # Out of the build's directory, which is about to be unmounted or deleted.
    cd /

    local mounted=false
    if [[ -z $RAID_MEMBERS ]] || mountpoint -q "$ROOT"; then
        mounted=true
    fi
    if [[ $mounted == true && -d $ROOT ]]; then
        [[ -e $ROOT/$MARKER ]] || die "$ROOT has no $MARKER: it is not the build's, and is left alone"
        for job in run upload tracing; do
            if [[ -e $STEPS/$job.lock ]] && job_running "$job"; then
                die "the $job job is running; stop it first (run.sh --stop, or upload.sh --stop)"
            fi
        done
    fi
    mapfile -t packages < <(added_packages)
    if [[ ${#packages[@]} -gt 0 ]]; then
        extra=$(collateral "${packages[@]}")
    fi

    say "This removes:"
    if [[ $mounted == true ]]; then
        for archive in "${ARCHIVES[@]}"; do
            while IFS= read -r file; do
                [[ -e $file ]] || continue
                say "  $file ($(du -h "$file" | cut -f1)): upload it first, with upload.sh"
            done < <(archive_files "$archive")
        done
    fi
    [[ -n $SWAPFILE ]] && say "  the swap file, $SWAPFILE"
    if [[ -n $RAID_MEMBERS ]]; then
        say "  the array $ARRAY at $ROOT, everything on it, and what marks its disks as used:"
        while read -r member; do say "    $member"; done < <(members)
    elif [[ -d $ROOT ]]; then
        say "  $ROOT ($(du -sh "$ROOT" 2>/dev/null | cut -f1))"
    fi
    [[ $keep_tree == false ]] && say "  this tree, $TREE"
    if [[ ${#packages[@]} -gt 0 && -z $extra ]]; then
        say "  the packages installed since setup: ${packages[*]}"
    elif [[ ${#packages[@]} -gt 0 ]]; then
        say "  no package: removing ${packages[*]} would also remove $(paste -sd ' ' <<<"$extra")"
    fi
    say "  the record, $STATE_DIR"
    if [[ $assume_yes == false ]]; then
        { read -r -p 'Type yes to go on: ' answer </dev/tty; } 2>/dev/null ||
            die "no terminal to ask on; pass --yes"
        [[ $answer == yes ]] || die "left alone"
    fi

    if [[ -n $SWAPFILE ]] && swapping "$SWAPFILE"; then
        say "turning off the swap"
        as_root swapoff "$SWAPFILE"
    fi

    if [[ -n $RAID_MEMBERS ]]; then
        if mountpoint -q "$ROOT"; then
            as_root umount "$ROOT" ||
                die "$ROOT is busy: leave it in every shell, then run this again"
        fi
        while read -r member; do
            [[ -b $member ]] || { say "  $member is gone; skipped"; continue; }
            # The array holding the disk, by whatever number a reboot gave it.
            for holder in /sys/block/"$(basename "$member")"/holders/md*; do
                [[ -e $holder ]] && as_root mdadm --stop "/dev/$(basename "$holder")"
            done
            say "erasing the array's marks on $member"
            as_root mdadm --zero-superblock "$member" 2>/dev/null || true
            as_root wipefs -a -q "$member"
        done < <(members)
        [[ $ROOT_EXISTED == yes ]] || as_root rmdir "$ROOT"
    elif [[ -d $ROOT ]]; then
        say "deleting $ROOT"
        if [[ $ROOT_EXISTED == yes ]]; then
            as_root find "$ROOT" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
        else
            as_root rm -rf "$ROOT"
        fi
    fi

    if [[ ${#packages[@]} -gt 0 && -z $extra ]]; then
        say "removing ${packages[*]}"
        as_root env DEBIAN_FRONTEND=noninteractive apt-get purge -y -qq "${packages[@]}"
    fi

    if [[ $keep_tree == true ]]; then
        [[ -L $TREE/crates/arpentry-basemap/data ]] && rm -f "$TREE/crates/arpentry-basemap/data"
    else
        [[ -f $TREE/scripts/planet/clean.sh && -f $TREE/Cargo.toml && $TREE != "$HOME" ]] ||
            die "$TREE does not look like the tree this came from; left alone"
        say "deleting $TREE"
        rm -rf "$TREE"
    fi

    as_root rm -rf "$STATE_DIR"
    say "clean."
}

# Everything is in `main`, read whole before it runs, so deleting this file midway changes
# nothing.
main "$@"
exit
