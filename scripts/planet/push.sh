#!/usr/bin/env bash
#
# Copies this tree to the server the planet is built on, from the machine it is checked out
# on:
#
#     scripts/planet/push.sh debian@server               # into ~/arpentry-maps there
#     scripts/planet/push.sh debian@server builds/maps   # or another directory
#
# What is sent is what git would commit: the tracked files and the untracked ones that are
# not ignored, uncommitted changes included. So nothing ignored goes -- no `target`, no
# `node_modules`, no `data`, no secrets in `.dev.vars` -- and the server needs no access to
# the repository. It goes as a tar stream over ssh, because tar is on every server and rsync
# is not. Pushing again overwrites what changed; a file deleted here stays there.
#
# Then, on the server: `scripts/planet/setup.sh`, `scripts/planet/run.sh`,
# `scripts/planet/upload.sh`, and in the end `scripts/planet/clean.sh` (docs/planet.md).

set -euo pipefail

die() { printf 'push.sh: %s\n' "$*" >&2; exit 1; }

[[ $# -ge 1 && $# -le 2 && $1 != -* ]] || {
    printf 'usage: push.sh <ssh destination> [<directory on the server>]\n' >&2
    exit 2
}
readonly host=$1
readonly dir=${2:-arpentry-maps}

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || die "not in a git checkout"

# macOS's tar would add its resource forks and extended attributes as `._` files.
options=()
if tar --version 2>/dev/null | grep -q bsdtar; then
    export COPYFILE_DISABLE=1
    options+=(--no-mac-metadata --no-xattrs)
fi

# `ls-files` still lists a tracked file deleted from the working tree; tar would fail on it.
files() {
    git ls-files -z --cached --others --exclude-standard |
        while IFS= read -r -d '' file; do
            if [[ -e $file || -L $file ]]; then printf '%s\0' "$file"; fi
        done
}

count=$(files | tr -cd '\0' | wc -c | tr -d ' ')
printf 'sending %s files to %s:%s\n' "$count" "$host" "$dir"
# The directory is quoted here to be read by the shell there.
# shellcheck disable=SC2029
files | tar ${options[@]+"${options[@]}"} --null -T - -czf - |
    ssh "$host" "mkdir -p $(printf '%q' "$dir") && tar -xzf - -C $(printf '%q' "$dir")"

printf 'done. On the server:\n  cd %s && scripts/planet/setup.sh\n' "$dir"
