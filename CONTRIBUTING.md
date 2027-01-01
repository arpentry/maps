# Contributing

Arpentry Maps is a small project, and its code is open: use it, change it, and fork it to take it
where you need it to go. What follows is as useful to a fork as it is here.

Bug reports and questions are welcome, as issues on
[arpentry/maps](https://github.com/arpentry/maps). Changes come mostly from people we already work
with, so talk to us in an issue before you write one for this repository. A vulnerability is
reported in private, as [SECURITY.md](SECURITY.md) says.

## Setup

- [rustup](https://rustup.rs/) and a C compiler. `rust-toolchain.toml` pins the compiler, its
  components and the `wasm32-unknown-unknown` target, and rustup installs them at the first
  `cargo` command.
- Node, the version in `.node-version`, only to run or deploy a Worker: `npm ci` at the root
  installs Wrangler.

The [quickstart](README.md#quickstart) needs no map data. No test downloads any either: the
fixtures are in the tree. The Workers' README says what else building one takes
([crates/arpentry-worker](crates/arpentry-worker/README.md)).

## Checks

CI (`.github/workflows/ci.yml`) runs these on every pull request, with a warning counted as an
error. Run those your change touches before you open one:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p arpentry-worker --target wasm32-unknown-unknown --all-targets -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --document-private-items
```

- **The second clippy** is the only check of the Workers' runtime: those modules exist only on
  wasm32, and the workspace's build never compiles them.
- **The oldest compiler.** CI also checks the workspace on the root `Cargo.toml`'s
  `rust-version`. If your change or a dependency needs a newer one, raise it there.
- **The Workers' packaging.** CI also packages the three as a deploy would, and sends them
  nowhere: `npm run package`.

## Conventions

[docs/design-principles.md](docs/design-principles.md) holds the defaults for writing and
reviewing code here. [CLAUDE.md](CLAUDE.md) gives the same rules to coding agents. The ones
that come up most:

- **A shared fact is declared once.** Package metadata, dependency versions and lints live in
  the root `Cargo.toml`, and members inherit them.
- **`unsafe` is denied.** Lifting that takes an `#[expect(unsafe_code, reason = "...")]` and a
  `// SAFETY:` comment that states the contract. Prefer `#[expect]` to `#[allow]` for any lint.
- **Comments say what the code cannot**: why, the contract, the units.
- **A document that a change makes false changes with it.** Crates document themselves; what
  spans several is in [docs/](docs/README.md).
- **A number is measured.** Say on what, and when it is an estimate say that.

### Adding a crate

```sh
cargo new --lib crates/arpentry-<name>
```

`members = ["crates/*"]` picks it up. Give its manifest the inherited fields
(`version.workspace = true` and so on, the licence included), a `description` and
`[lints] workspace = true`. Register it under `[workspace.dependencies]` if other crates depend
on it, and add its row to the README's *Layout*.

### Code from elsewhere

Read how others solved a problem, then design your own answer to it: an idea is credited in
[NOTICE](NOTICE). Where a port or a copy is the better choice, say so in the pull request. A
port says `Ported from` at the top of its file, with the project, the source file and its
licence, and both go in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) with the text the
licence asks for. Test data is made by a script beside it rather than copied.
A new data source goes in [docs/data.md](docs/data.md).

A dependency is under a permissive licence: none under the GPL, the LGPL or the AGPL is added.

## Commits

One change, one commit. The subject is a sentence saying what is now true, not what was done:

```text
A route across continents draws its profile and frames the map: no spread of its points
```

The body says why, in prose: what was wrong or missing, what the change does about it, and what
was measured or tried, on what. Say what was not tested too.

## Pull requests

A pull request follows from a conversation. It says what it changes, why, and how you checked it.
A maintainer decides what is merged. Merging deploys nothing: `www.arpentry.com` takes this
repository at a commit it names.

## Licence

By sending a contribution you agree that it is under the [Apache License 2.0](LICENSE), as its
section 5 says, and that you have the right to give it.
