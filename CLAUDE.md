# arpentry-maps

A Cargo workspace of crates under `crates/`, listed in the root README's *Layout*;
`crates/arpentry-cli` builds the `arpentry` binary. `members = ["crates/*"]` picks up new
crates automatically.

Beside it, npm workspaces under `apps/`: `tiles`, `places` and `routes`, which are
`crates/arpentry-worker` deployed three times to Cloudflare, its `SERVICE` variable saying
which. `docs/deploying.md` has which host each answers at.

The page at `www.arpentry.com`, its API and what else stands on these Workers are in a private
repository, which builds on a commit of this one. "The page" in a comment is that one. Nothing
here names a path of that repository or describes what only it does.

`docs/README.md` is the index of the design documents. A change that makes one false changes it.

## Commands

```sh
cargo build --workspace
cargo test --workspace --all-features
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p arpentry-worker --target wasm32-unknown-unknown --all-targets -- -D warnings
cargo clippy -p arpentry-worker --target wasm32-unknown-unknown --no-default-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --document-private-items
cargo run -p arpentry-cli -- version
npm ci && npm run package
```

CI (`.github/workflows/ci.yml`) runs these with `RUSTFLAGS: -D warnings`, so a warning fails
the build, and builds the workspace on the MSRV toolchain. It deploys nothing. `CONTRIBUTING.md`
says the same at length, and how commits are written.

The Worker's runtime modules are `cfg(target_arch = "wasm32")`: a change to them is checked
only by the wasm32 clippy lines. What it exports there (`serve::handle`, `admission`, `about`,
`serve::Gazetteer`) is what a Worker built on it uses, so a change to one breaks that Worker.

## Conventions

- Edition 2024, and the MSRV is the root `Cargo.toml`'s `rust-version`: the oldest compiler
  the workspace builds on, dependencies included. Clippy and CI read it from there, so it is
  stated nowhere else; raise it there when a crate or a dependency needs a newer compiler.
- The newest compiler is pinned too, in `rust-toolchain.toml`, for every build, here and in CI.
  A Rust upgrade is a commit that changes its `channel` and fixes what the new clippy finds,
  since CI fails on any warning.
- `unsafe_code = "deny"`; `clippy::all` and `clippy::pedantic` at `warn`. The root
  `Cargo.toml` says why it is `deny` and not `forbid`. Lifting it anywhere needs an
  `#[expect(unsafe_code, reason = ...)]` and a `// SAFETY:` comment stating the contract.
- Declare shared facts once: package metadata, dependency versions and lints live in the
  root `Cargo.toml`. Member crates inherit with `.workspace = true`, and a new crate adds
  `[lints] workspace = true` rather than repeating them.
- Prefer `#[expect(...)]` over `#[allow(...)]` for a lint you intend to stop needing — it
  warns once it is no longer required.

## Design

@docs/design-principles.md
