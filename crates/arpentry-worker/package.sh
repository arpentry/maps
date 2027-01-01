#!/usr/bin/env bash
#
# Packages this crate as a Worker: the wasm and its JavaScript shim, under `build/`.
# `apps/tiles`, `apps/places` and `apps/routes` deploy what this writes, and run it as their
# build.
#
# On a machine set up as the README says, it is `worker-build --release` and nothing more.
# On a build machine (`CI=true`, which GitHub Actions sets), it first installs what the README
# asks for and is missing: Rust if the image has none, the wasm target and the packager.
#
#     package.sh [crate]
#
# `crate` is the directory of a Worker built on this one, in a workspace of its own whose
# `Cargo.lock` is two directories up; without it, this crate.

set -euo pipefail

cd "${1:-$(dirname "${BASH_SOURCE[0]}")}"

die() { printf 'package.sh: %s\n' "$*" >&2; exit 1; }

# The packager is released with the `worker` crate and writes the shim for that version of
# it, so its version is the one `Cargo.lock` pins the crate at, read from there rather than
# written here a second time.
WORKER_BUILD=$(awk '/^name = "worker"$/ { getline; gsub(/^version = "|"$/, ""); print; exit }' \
    ../../Cargo.lock)
readonly WORKER_BUILD
[[ -n $WORKER_BUILD ]] || die "no worker crate in Cargo.lock"

# Where rustup puts cargo, and so where a fresh install is found.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

if [[ ${CI:-} == true ]]; then
    command -v rustup >/dev/null ||
        curl -sSf https://sh.rustup.rs |
        sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
    # The toolchain `rust-toolchain.toml` pins, with its wasm target.
    rustup toolchain install
    # Nothing to do when that version is already installed; another one is replaced.
    cargo install worker-build --version "$WORKER_BUILD" --locked
fi

installed=$(worker-build --version 2>/dev/null | awk '{ print $NF }') ||
    die "worker-build is not installed: cargo install worker-build --version $WORKER_BUILD --locked"
[[ $installed == "$WORKER_BUILD" ]] ||
    die "worker-build $installed is installed and the worker crate is $WORKER_BUILD:" \
        "cargo install worker-build --version $WORKER_BUILD --locked"

worker-build --release
