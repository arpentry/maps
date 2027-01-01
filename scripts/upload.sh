#!/usr/bin/env bash
#
# Puts an archive in the bucket the Workers read, under the key the Worker that reads it
# names.
#
#     R2_ACCESS_KEY_ID=... R2_SECRET_ACCESS_KEY=... scripts/upload.sh data/switzerland.pmtiles
#
# Which Worker reads a file is in its first bytes: a PMTiles archive is the tiles', a
# gazetteer and an items archive the places', a routing archive the routes'. The bucket and
# the key are read out of that Worker's `wrangler.toml`, so the pair a Worker binds and the
# pair an upload writes cannot drift apart. They are the ones beside this script, or, for a
# deployment whose configurations are kept elsewhere, those of the directory `ARPENTRY_APPS`
# names, which holds a `tiles`, a `places` and a `routes` as `apps` here does:
#
#     PMTiles archive   apps/tiles    ARCHIVE_KEY
#     gazetteer         apps/places   SEARCH_KEY
#     items archive     apps/places   ITEMS_KEY
#     routing archive   apps/routes   ROUTING_KEY, for a car's: the one profile the Worker serves
#
# Pass `--name` or `--key` to write some other key into the same bucket: an archive staged
# before the Worker's key is pointed at it. `--name` gives the key the archive has in a build
# of that name, as the keys the configurations here hold are those of a build named `map`:
#
#     PMTiles archive   <name>.pmtiles
#     gazetteer         <name>.gazetteer
#     items archive     <name>.items
#     routing archive   <name>.routing
#
# so the archives of one build go up under one name, and the Workers are pointed at them
# together. A routing key says nothing of the format's version, which only the reader
# deployed with it reads: an archive of a new version is staged with `--key` and named in
# the commit that deploys its reader. What is printed before anything is sent says whether the
# Worker so configured reads the key -- the upload is what it serves as soon as it is whole --
# or another, and `--dry-run` stops there, asking nothing of R2 and needing no token.
#
# A file that is none of these is an archive of a Worker built on this one: it goes into the
# tiles' bucket, which every Worker reads, under the `--key` it is given.
#
# Only which archive a file is gets checked here, not its version. Which versions a Worker
# reads is its reader's to say, and it says so when it opens one: a way in that names the
# new generation answers with a 503 giving the version found and the one expected.
#
# Why not `wrangler r2 object put`: wrangler refuses a file over 300 MiB
# (`MAX_UPLOAD_SIZE_BYTES` in its `src/r2/constants.ts`), and an exported archive is bigger
# than that. This goes over R2's S3 API instead, which takes the file in parts. That needs
# an R2 API token -- an access key id and a secret -- which is a different credential from
# the OAuth token `wrangler login` leaves behind, and wrangler cannot mint one:
#
#     Cloudflare dashboard -> R2 -> API -> Manage API tokens -> Create,
#     "Object Read & Write", this bucket.
#
# Replacing the object is the normal way to publish: a Worker's generation is the object's
# ETag, so every URL under it changes with the bytes and nothing cached under the old
# generation is ever asked for again. A part-wise upload makes an ETag of the form
# `<md5>-<parts>`, which `route::generation` keeps as it keeps any other.

set -euo pipefail

APPS="${ARPENTRY_APPS:-$(dirname "${BASH_SOURCE[0]}")/../apps}"
APPS="$(cd "$APPS" && pwd)"
readonly APPS
# 741 MiB in ~12 parts. R2 allows 10,000, and rclone sends larger parts by itself to a file
# that would need more: the planet's 219 GB went up in 3,264.
readonly CHUNK=64M
readonly CONCURRENCY=4

die() { printf 'upload.sh: %s\n' "$*" >&2; exit 1; }

usage() {
    cat >&2 <<'EOF'
usage: upload.sh [--name <name> | --key <key>] [--yes] [--dry-run] <file>

  --name      write the key the archive has in a build of this name, such as planet
  --key       write this object key
              (default: the key the Worker reading the file names)
  --yes       replace an existing object without asking
  --dry-run   say what would be written where, and stop

environment:
  ARPENTRY_APPS                            the directory of the Workers' configurations
                                           (default: apps, beside this script's directory)
  R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY   an R2 API token (see the note in this file)
  CLOUDFLARE_ACCOUNT_ID                    optional; otherwise taken from `wrangler whoami`
EOF
    exit 2
}

file=
key=
name=
assume_yes=false
dry_run=false
while [[ $# -gt 0 ]]; do
    case "$1" in
        --key) [[ $# -ge 2 ]] || usage; key=$2; shift 2 ;;
        --name) [[ $# -ge 2 ]] || usage; name=$2; shift 2 ;;
        --yes|-y) assume_yes=true; shift ;;
        --dry-run) dry_run=true; shift ;;
        -h|--help) usage ;;
        -*) die "unknown option '$1'" ;;
        *) [[ -z $file ]] || die "one file at a time, and '$file' was already given"; file=$1; shift ;;
    esac
done
[[ -n $file ]] || usage
[[ -z $key || -z $name ]] || die "--key is the whole key and --name the build's: pass one"

[[ -f $file ]] || die "'$file' is not a file"
size=$(wc -c <"$file" | tr -d ' ')
[[ $size -gt 0 ]] || die "'$file' is empty"

# Which Worker reads the file, the variable of its configuration that names the key, and
# what a build's name is followed by in the key.
magic=$(head -c 8 "$file" | LC_ALL=C tr -d '\0')
case $magic in
    PMTiles*) app=tiles; variable=ARCHIVE_KEY; extension=pmtiles; what='tile archive' ;;
    ARSG*) app=places; variable=SEARCH_KEY; extension=gazetteer; what=gazetteer ;;
    ARWD*) app=places; variable=ITEMS_KEY; extension=items; what='items archive' ;;
    ARPROUTE) app=routes; variable=ROUTING_KEY; extension=routing; what='routing archive' ;;
    *)
        [[ -n $key ]] || die "'$file' is none of the archives a Worker here reads: pass --key"
        app=tiles; variable=; extension=; what='of a kind no Worker here reads'
        ;;
esac
readonly config="$APPS/$app/wrangler.toml"
[[ -f $config ]] || die "no $config"

# `key = "value"`, the first such assignment, with comments and whitespace ignored. Enough
# for the shape the wrangler.toml files have here; it is not a TOML parser.
setting() {
    sed -n -E "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\"([^\"]*)\".*/\1/p" "$config" | head -1
}

bucket=$(setting bucket_name)
[[ -n $bucket ]] || die "no bucket_name in $config"

# A routing archive is one profile's, as its header says, and the routes Worker serves a
# car's alone (`PROFILE` in `crates/arpentry-worker/src/route.rs`): another profile's has no
# key to go under, and under the car's it would answer every route for the wrong traveller.
if [[ $app == routes ]]; then
    profiles=(car bike foot)
    index=$(od -An -tu4 -j12 -N4 "$file" | tr -d ' ')
    profile=${profiles[$index]:-}
    [[ -n $profile ]] || die "'$file' names profile $index, which is none of car, bike and foot"
    [[ $profile == car ]] ||
        die "'$file' is the $profile archive, and the routes Worker serves the car's alone"
    what="$profile $what"
fi

[[ -z $variable ]] || what="the $what apps/$app reads"

# The key the Worker reads the archive under, or nothing where its configuration names none; and
# the key a build's name gives it.
reads=
[[ -z $variable ]] || reads=$(setting "$variable")
[[ -z $name ]] || key="$name.$extension"
if [[ -z $key ]]; then
    [[ -n $reads ]] || die "no $variable in $config; pass --name or --key"
    key=$reads
fi

printf 'archive  %s, %s (%s bytes)\n' "$file" "$what" "$size"
printf 'target   %s/%s, by %s\n' "$bucket" "$key" "$config"
if [[ -z $variable ]]; then
    live=false
    printf 'unknown  no configuration says which key it reads this under\n'
elif [[ $key == "$reads" ]]; then
    live=true
    printf 'live     apps/%s reads this key: it serves the upload as soon as it is whole\n' "$app"
else
    live=false
    printf 'staged   apps/%s reads %s: it serves the upload once %s names this key\n' \
        "$app" "${reads:-no such archive}" "$variable"
fi
[[ $dry_run == false ]] || exit 0

command -v rclone >/dev/null || die "rclone is not installed (brew install rclone)"
[[ -n ${R2_ACCESS_KEY_ID:-} ]] || die "R2_ACCESS_KEY_ID is not set (see the note in this file)"
[[ -n ${R2_SECRET_ACCESS_KEY:-} ]] || die "R2_SECRET_ACCESS_KEY is not set"

account=${CLOUDFLARE_ACCOUNT_ID:-}
if [[ -z $account ]]; then
    # The id column of `wrangler whoami`'s table: 32 hex characters.
    account=$(npx --yes wrangler whoami 2>/dev/null | grep -oE '[0-9a-f]{32}' | head -1) || true
    [[ -n $account ]] || die "could not read the account id; set CLOUDFLARE_ACCOUNT_ID"
    [[ $(npx --yes wrangler whoami 2>/dev/null | grep -cE '[0-9a-f]{32}') -eq 1 ]] ||
        die "more than one account; set CLOUDFLARE_ACCOUNT_ID to choose"
fi

# Configured through the environment rather than `rclone config`, so the token stays out of
# a file on disk, and out of the command line where `ps` would show it.
export RCLONE_CONFIG_R2_TYPE=s3
export RCLONE_CONFIG_R2_PROVIDER=Cloudflare
export RCLONE_CONFIG_R2_ACCESS_KEY_ID=$R2_ACCESS_KEY_ID
export RCLONE_CONFIG_R2_SECRET_ACCESS_KEY=$R2_SECRET_ACCESS_KEY
export RCLONE_CONFIG_R2_ENDPOINT="https://$account.r2.cloudflarestorage.com"
export RCLONE_CONFIG_R2_REGION=auto
# The token is scoped to one bucket, so let it not ask whether the bucket exists.
export RCLONE_CONFIG_R2_NO_CHECK_BUCKET=true

readonly remote="R2:$bucket/$key"

# What R2 said when it refused a question, which the message that stops the upload repeats.
refused=$(mktemp)
trap 'rm -f "$refused"' EXIT

# `lsf --format s` answers with the size alone, and `st` with the modification time after
# it; either answers nothing when the key holds nothing. Asked the same question, `lsjson`
# answers `[` and `]` on two lines, which command substitution hands back as a bare `[` --
# equal to neither `[]` nor a real answer, so an absent object read as a present one of
# unknown size.
#
# It fails only when R2 refuses to answer: a token that is not one, as an access key id
# pasted short, or one for another bucket. That stops the upload, saying why; with the
# error thrown away, `set -e` stopped it after the target line and said nothing.
stamp() { rclone lsf --format st "$remote" 2>"$refused" | tr -d '[:space:]'; }
asked() { die "R2 would not say what $remote holds: $(tail -1 "$refused")"; }

before=$(stamp) || asked
if [[ -n $before ]]; then
    printf 'replacing an object of %s bytes already at that key\n' "${before%%;*}"
    if [[ $assume_yes != true ]]; then
        { read -r -p 'replace it? [y/N] ' answer </dev/tty; } 2>/dev/null ||
            die "no terminal to ask on; pass --yes"
        [[ $answer == [yY]* ]] || die "left alone"
    fi
fi

# A terminal is shown the transfer as it goes; a log gets a line a minute.
if [[ -t 1 ]]; then
    shown=(--progress)
else
    shown=(--stats 1m --stats-one-line --stats-log-level NOTICE)
fi

# `--s3-no-head`: once the last part is in, rclone asks for the object again to see that it
# is whole, and the one Debian 13 packages (1.60) asks for it by the version id the upload
# answered with. R2 keeps no versions and answers 501, so every upload from the planet's
# server ended in an error and a second attempt, which found the object whole. Not asking
# loses nothing: what the object holds is asked just below, by its key alone.
rclone copyto "$file" "$remote" \
    "${shown[@]}" \
    --s3-chunk-size "$CHUNK" \
    --s3-upload-concurrency "$CONCURRENCY" \
    --s3-no-head \
    --retries 3

# Trust the upload only as far as the bytes that came back.
after=$(stamp) || asked
uploaded=${after%%;*}
[[ $uploaded == "$size" ]] ||
    die "the object holds $uploaded bytes and the file is $size; it is not what it should be"

printf 'done: %s/%s, %s bytes\n' "$bucket" "$key" "$uploaded"

# rclone sends nothing when the object already holds the file it was given -- same size, and
# the modification time it wrote with it. That is what makes a second run of this script
# cheap, but it means a run can succeed having changed nothing, and the generation every URL
# carries is the object's tag: unchanged object, unchanged generation, unchanged map. Worth
# saying, because the archive that was meant to replace this one is then still on the disk.
if [[ -n $before && $after == "$before" ]]; then
    printf 'nothing was sent: the object already held these bytes, so the generation and\n'
    printf 'what the map draws are as they were.\n'
elif [[ $live == true ]]; then
    printf 'the way in of apps/%s names the new generation.\n' "$app"
elif [[ -z $variable ]]; then
    printf 'a Worker that reads this key serves it from now on.\n'
else
    printf 'apps/%s serves what it did, until %s names this key.\n' "$app" "$variable"
fi
