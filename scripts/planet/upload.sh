#!/usr/bin/env bash
#
# Puts the archives `run.sh` built in the bucket the Workers read (docs/planet.md), from the
# server, which has them and a fast link:
#
#     scripts/planet/upload.sh --dry-run           # says what would go where, and stops
#     scripts/planet/upload.sh                     # every archive that is built
#     scripts/planet/upload.sh tiles search        # some of them
#     scripts/planet/upload.sh --name planet-2     # beside the ones the Workers read
#     scripts/planet/upload.sh                     # while it runs: follow it again
#     scripts/planet/upload.sh --stop              # stop it
#
# The archives are the tiles, the gazetteer (`search`), the items and the routing's, which is
# the car's.
# One goes up only once the stage that writes it is done, so an upload may start while the
# build is still at a later stage: the tiles go up while the routing is built.
#
# Each is handed to `scripts/upload.sh`, which knows the bucket and the keys. An archive
# goes under the key it has in a build named `planet`, or `--name`: `planet.pmtiles`,
# `planet.gazetteer`, `planet.items` and `planet.routing`. Where a Worker's `wrangler.toml`
# names that key, the Worker deployed from it serves the archive as soon as it is whole;
# where it names another, the archive waits beside the one being served until that line
# changes and is deployed. What is printed before anything is sent says which, archive by
# archive, and nothing is sent before a yes.
#
# The upload runs as the build does: in the background, in a session of its own, so that
# neither a closed connection nor a Ctrl-C ends the hour the tiles take. Its log is
# logs/upload.log. It reads R2's token from the environment it is started in, which is the
# only place the token is:
#
#     R2_ACCESS_KEY_ID=... R2_SECRET_ACCESS_KEY=... CLOUDFLARE_ACCOUNT_ID=... \
#         scripts/planet/upload.sh
#
# and, where the Workers' configurations are not this tree's, the directory they are in from
# `ARPENTRY_APPS`. The header of `scripts/upload.sh` says where such a token is made. The
# account's id is asked for too, since the server has no wrangler to read it with.
#
# An archive already in the bucket as it is here is not sent again, so the command is run
# again after a failure, or once a later stage has finished.

set -euo pipefail
# shellcheck source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

readonly UPLOAD=$TREE/scripts/upload.sh

usage() {
    cat >&2 <<EOF
usage: upload.sh [--name <name>] [--dry-run] [--yes] [<archive>...]
       upload.sh --stop

  starts the upload in the background, or finds it running, and follows its log;
  Ctrl-C stops the following and the upload goes on
  archives: ${ARCHIVES[*]}
  with none named, every archive that is built
  --name      the build's name in the bucket (default planet, or planet-overture for the
              Overture flavor): its tiles are <name>.pmtiles
  --dry-run   say what would go where, and stop
  --yes       do not ask before sending
  --stop      stop the upload

environment: R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY, CLOUDFLARE_ACCOUNT_ID, and
             ARPENTRY_APPS, the directory of the Workers' configurations if not apps
EOF
    exit 2
}

is_archive() {
    local archive
    for archive in "${ARCHIVES[@]}"; do [[ $archive == "$1" ]] && return 0; done
    return 1
}

# The files to send, one per line: those of the archives named, each of which must be built,
# or of every archive that is.
files() {
    local archive file
    for archive in "${ARCHIVES[@]}"; do
        if [[ $# -gt 0 ]]; then
            [[ " $* " == *" $archive "* ]] || continue
            archive_built "$archive" ||
                die "the $archive are not built: the stage of run.sh that writes them has not finished"
        else
            archive_built "$archive" || { say "not built, and left out: $archive" >&2; continue; }
        fi
        while IFS= read -r file; do
            [[ -f $file ]] || die "$file is missing, though the stage that writes it is done"
            printf '%s\n' "$file"
        done < <(archive_files "$archive")
    done
}

confirm() {
    local answer
    { read -r -p 'Type yes to send them: ' answer </dev/tty; } 2>/dev/null ||
        die "no terminal to ask on; pass --yes"
    [[ $answer == yes ]] || die "left alone"
}

main() {
    # Each flavor's archives go beside the other's, and never over them.
    local name=planet selected=() dry_run=false assume_yes=false stopping=false
    [[ $FLAVOR == openstreetmap ]] || name=planet-$FLAVOR
    local arguments=("$@") sending file
    while [[ $# -gt 0 ]]; do
        case $1 in
            --name) [[ $# -ge 2 ]] || usage; name=$2; shift 2 ;;
            --dry-run) dry_run=true; shift ;;
            --yes|-y) assume_yes=true; shift ;;
            --stop) stopping=true; shift ;;
            -h|--help) usage ;;
            -*) die "unknown option '$1'" ;;
            *) is_archive "$1" || die "no archive '$1'; the archives are ${ARCHIVES[*]}"
               selected+=("$1"); shift ;;
        esac
    done
    [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] ||
        die "--name '$name' is no name: letters, digits, dots and dashes"

    load_record || die "setup.sh has not been run on this server"
    paths
    require_mounted
    [[ $(id -un) == "$OWNER" ]] || die "run it as $OWNER, who owns $ROOT"
    if [[ $stopping == true ]]; then
        job_stop upload 'the upload' || true
        return 0
    fi
    # Found running, it is followed, whatever was asked for; a dry run only says.
    if ! job_detached upload && [[ $dry_run == false ]] && job_running upload; then
        job_start upload 'the upload' ${arguments[@]+"${arguments[@]}"}
        return
    fi

    # Assigned apart from its declaration, so that a failure in `files` stops this too.
    sending=$(files ${selected[@]+"${selected[@]}"})
    [[ -n $sending ]] || die "nothing to send: no archive is built"

    if job_detached upload; then
        job_begin upload
        say "" && say "==== the upload starts, $(date -Is)${arguments[*]:+: ${arguments[*]}}"
        while IFS= read -r file; do
            say "" && say "=== $file, $(date -Is)"
            "$UPLOAD" --name "$name" --yes "$file" </dev/null
        done <<<"$sending"
        say "" && say "==== the upload is done, $(date -Is)"
        return 0
    fi

    # What would go where, before anything is asked of R2 or of whoever runs this.
    while IFS= read -r file; do
        "$UPLOAD" --name "$name" --dry-run "$file"
        say ""
    done <<<"$sending"
    [[ $dry_run == false ]] || return 0

    command -v rclone >/dev/null || die "rclone is not installed; setup.sh installs it"
    [[ -n ${R2_ACCESS_KEY_ID:-} && -n ${R2_SECRET_ACCESS_KEY:-} && -n ${CLOUDFLARE_ACCOUNT_ID:-} ]] ||
        die "set R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY and CLOUDFLARE_ACCOUNT_ID (see the note in this file)"
    [[ $assume_yes == true ]] || confirm
    job_start upload 'the upload' ${arguments[@]+"${arguments[@]}"}
}

# Read whole before it runs, so that a push replacing this file midway changes nothing.
main "$@"
exit
