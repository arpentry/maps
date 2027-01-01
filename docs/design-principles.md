# Software Design Principles

Distilled from John Ousterhout, *A Philosophy of Software Design*. Use these as defaults
when writing or reviewing code anywhere in this tree.

Project conventions are part of "obvious code": edition 2024 and the MSRV the root
`Cargo.toml` declares,
`unsafe_code = "deny"`, `clippy::all` and `clippy::pedantic` at `warn`, and one
declaration site for shared facts — package metadata, dependency versions and lints live
in the root `Cargo.toml` and members inherit them with `.workspace = true`.

The examples below are sketches chosen to illustrate a principle. They are not a map of
code that exists in this tree; when a real module earns a citation, cite it by path.

## Manage complexity

Complexity makes software hard to understand and change. It is the enemy. It appears as
change amplification (one change forces many edits), cognitive load (you must know too
much), and unknown unknowns (you cannot tell what to change). Its two causes are
**dependencies** and **obscurity**.

Complexity accumulates one small compromise at a time. Tolerate none.

## Program strategically

Working code is not the goal; a good design is. Spend a steady fraction of effort
improving structure rather than bolting on the smallest patch that works. Boilerplate that
keeps a contract explicit can be the strategic choice over a clever mechanism that hides
it — pay now to keep the shape legible later.

```rust
// ✗ Each new failure mode bolted onto the call site.
if !path.exists()      { return Err("missing".into()); }
if magic != MBTILES    { return Err("bad format".into()); }

// ✓ One exhaustive type the caller matches once.
pub enum StoreError { NotFound, UnsupportedFormat, Corrupt { offset: u64 }, Io(std::io::Error) }
```

## Make modules deep

A module's interface is its cost; its functionality is its benefit. Deep modules hide
much behind little. Prefer a few deep modules to many shallow ones.

```rust
// ✗ Shallow: the caller resolves the archive layout, decompresses, and decodes.
let entry = index.lookup(z, x, y)?;
let raw = archive.read_range(entry.offset, entry.len)?;
let tile = codec.decompress(&raw, entry.compression)?;

// ✓ Deep: one call hides the index, the range read, and the codec.
let tile = store.get(TileCoord { z, x, y })?;
```

## Hide information

Each module should encapsulate one design decision and expose none of it. When two
modules share a secret, changing it changes both. Consolidate the secret.

```rust
// ✗ A handle that hands out the store's internal index couples every caller to the
//   on-disk layout — the one decision the module exists to own.

// ✓ The layout stays private; the handle carries only what identifies the store.
pub struct TileStore { source: Source, index: Index /* private */ }
```

## Generalize interfaces, specialize implementations

Make the interface general enough to describe without naming the caller; let the
implementation serve only today's need. General interfaces are smaller and decoupled.
A seam stated as a capability lets production and test share one code path.

```rust
// ✗ Bake the filesystem and the wall clock into the reader; nothing can drive it
//   deterministically under test.

// ✓ General capabilities, implemented once for production and once for tests.
pub trait Blob: Send + Sync { fn read_range(&self, offset: u64, len: usize) -> io::Result<Bytes>; }
pub trait Clock: Clone + Send + Sync { fn now(&self) -> Instant; }
```

## Keep layers distinct

Each layer should offer a different abstraction. Delete layers that only relay. Remove
pass-through methods and pass-through variables; carry cross-cutting values in a context.

```rust
// ✗ Adds nothing.
fn get(&self, c: TileCoord) -> Result<Tile> { self.inner.get(c) }

// ✓ Thread shared capabilities through a context, not through every signature.
fn run(&self, input: &Path, ctx: &Ctx) -> Result<Summary>;
```

## Pull complexity down

A simple interface used by many beats a simple implementation seen by one. Let the
implementer absorb hard cases; give callers sane defaults.

```rust
// ✗ Make the user run the sequence: open the archive, read the header, validate the
//   magic, build the index, then finally ask for a tile.

// ✓ One call composes the sequence; the order is the module's secret.
fn open(source: impl Into<Source>) -> Result<TileStore, StoreError>;
```

Pull down complexity about *how* the module works. Leave up choices about *what* the
caller wants: a default that serves the common case, an override for the rest.

## Define errors out of existence

Each error is a path the caller must handle. Redefine operations so the error vanishes;
otherwise mask it inside the module or handle many sites in one place.

```rust
// ✗ If constructing a coordinate could fail, every call site would branch on it.

// ✓ A validating constructor once at the edge; past it, the type is always well-formed,
//   so the accessors are infallible and have no failure case to handle.
impl TileCoord {
    pub fn new(z: u8, x: u32, y: u32) -> Option<Self>;  // the only fallible step
    pub fn parent(self) -> Option<Self>;                 // None at z = 0 is a value, not an error
    pub fn bounds(self) -> Envelope;                     // infallible
}
```

This is design, not `unwrap()`. Keep `Result` for genuine I/O and format failures;
eliminate the fake ones. And keep the two kinds apart: an expected outcome is a *value*
(`Option`, or a `Result<T, E>` in the return type's payload), distinct from a failure of
the operation itself — the type system then forces the caller to handle the real ones.

## Decide: together or apart

Combine code that shares information, is always used together, or cannot be understood
alone. Separate unrelated concerns. Splitting adds interfaces; split only for a clean
sub-task with a simple interface. The crate layout is this judgment applied: a new crate
under `crates/` should be a concern that stands alone behind a small interface, not a
folder of loosely related files.

Pull repeated logic into one function. Avoid conjoined methods you must read in pairs.

## Comment what code cannot

Comments record what the code cannot say: rationale, contracts, invariants, units. Do not
restate code. Document the interface apart from the implementation. If the contract is
hard to describe, the design is too complex.

```rust
/// Tile bounds in Web Mercator metres (EPSG:3857), not degrees.
/// Infallible: a `TileCoord` is validated at construction, so every coordinate has
/// bounds — callers need no error arm.
pub fn bounds(self) -> Envelope;
```

## Name precisely

A good name evokes one clear image and rules out the wrong ones. Use one word per concept,
consistently. A name you cannot choose signals a muddled design.

```rust
// ✗ read() for both "pull bytes off disk" and "decode an entity" blurs two concepts.
// ✓ One word per concept.
fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;   // bytes
fn decode(&self, block: &Block) -> Result<Vec<Entity>>;     // meaning
```

## Make code obvious

A reader should understand code quickly and correctly. Replace bare booleans and bare
numbers with named types. Follow the codebase's conventions even against your preference;
consistency cuts cognitive load.

```rust
// ✗ simplify(geom, 0.5, true, 4096)
// ✓ Named types state intent and units.
simplify(geom, Tolerance::pixels(0.5), Topology::Preserve, Extent::new(4096))
```

## Weigh trends and performance by complexity

A pattern, framework, or dependency earns its place only when it cuts complexity here.
Simple code is often the fastest and the easiest to optimize. Measure, find the critical
path, and remove work there — which usually simplifies the code. Know what the critical
path costs before deciding, so a technique inherited from slower hardware has to re-earn
its complexity against the numbers rather than against habit. A fast path is design when
its observable result is identical to the general one, and micro-optimization when it is
merely a second way to be right.

## Checklist

1. Does this cut complexity, or add it?
2. Strategic, or the smallest patch?
3. Is each module deep?
4. Does each module hide a decision? Does any leak?
5. General interface, specific implementation?
6. Distinct layers? Any pass-throughs?
7. Complexity pulled down, not pushed onto callers?
8. Any error definable out of existence?
9. Together or apart — no repetition, no conjoined methods?
10. Do comments give why and contracts, not restate code?
11. Names precise and consistent?
12. Two designs considered?
13. Obvious to a first reader, consistent with the code?

## Red flags

- **Shallow module** — interface as complex as implementation.
- **Information leakage** — one decision in two modules.
- **Temporal decomposition** — structure follows execution order, not hiding.
- **Pass-through** — a method or variable that only forwards.
- **Repetition** — the same logic in many places.
- **Special-general mixture** — a mechanism tangled with one use of it.
- **Conjoined methods** — two pieces understood only together.
- **Comment repeats code** — adds nothing.
- **Vague or hard-to-pick name** — often a design smell.
- **Nonobvious code** — understanding needs inference or distant reading.

---
*Examples are original paraphrases for design guidance, not quotations.*
