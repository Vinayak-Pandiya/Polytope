# Polytope

A voxel world engine built on one guarantee: **identical inputs yield bit-identical
outputs on every supported platform**, enforced in CI. M0 built that foundation; M1, in
progress, puts a generated, editable, persistent world and a single-player Bevy client on
top. [`docs/ROADMAP.md`](docs/ROADMAP.md) says what is done, what is open and how to work
here.

Start with `.claude/SPEC.md` (what), `.claude/PLAN.md` (in what order),
`.claude/VERIFICATION.md` (when it is done) and `.claude/PROJECT.md` (why the
shape is what it is).

## Layout

| Path | Contents |
|---|---|
| `crates/polytope-fixed` | `Fx`, `FxSmall`, `FxAng`; transcendentals. `no_std`, no dependencies. |
| `crates/polytope-field` | Goldilocks field, Poseidon — transcribed from Plonky2. `no_std`, no dependencies. |
| `crates/polytope-rng` | `SimRng`: counter-based randomness, Provable and Bulk paths. `no_std`. |
| `crates/polytope-f64` | Strict-IEEE `f64` transcendentals replacing libm. No dependencies. |
| `crates/polytope-benches` | Criterion benchmarks against the §9 budget. Tooling; not linted. |
| `crates/polytope-field-tests` | Plonky2 oracle for `polytope-field`'s goldens. **Outside the workspace**, own nightly, run by hand. |
| `crates/polytope-hash-derive` | `#[derive(CanonicalHash)]`: field order declared, completeness enforced. |
| `crates/polytope-sim-core` | Tick loop, entity storage, canonical tree hashing. `no_std` + `alloc`. |
| `crates/polytope-netsim` | Turmoil-based deterministic network harness. |
| `crates/polytope-testsim` | Toy simulation, fixed-point and strict-`f64` variants, used only as a subject for the harness. |
| `crates/polytope-voxel` | M1: voxels, sections, canonical form, section hashing, edits. `no_std` + `alloc`. |
| `crates/polytope-worldgen` | M1: in-house noise, density pipeline, descriptors, deposits. `no_std` + `alloc`. |
| `crates/polytope-store` | M1: canonical record encoding, the `ChunkStore` trait, redb and in-memory backends. |
| `crates/polytope-mesh` | M1: Surface Nets, LOD, skirts over sampled fields. |
| `crates/polytope-ui` | M1: widget layer on Bevy UI. |
| `crates/polytope-bridge` | M1: sim thread, channels, snapshots — the only sim/presentation crossing. |
| `crates/polytope-client` | M1: single-player Bevy client. |
| `crates/polytope-worldtool` | M1: persistence and the world's command line: gate files, saves, inspection, fuzz. |
| `xtask` | Determinism lint, cross-platform hash comparison, build-environment tooling. |

## First thing to run on a new machine

```bash
cargo xtask preflight
```

Rust comes from [rustup](https://rustup.rs), which installs the pinned compiler by itself.
On Windows it needs the Visual Studio C++ build tools with a Windows SDK; on Linux, the
packages in the "Install Bevy's Linux build dependencies" step of
`.github/workflows/ci.yml`.

It checks that your toolchain matches the pin, that this host has an explicit
`-C target-cpu`, and that nothing in your environment has overridden the pinned
codegen flags. **Run it before trusting a local replay result.**

The `RUSTFLAGS` hazard hits developer machines harder than it hits CI. A variable
set once in a shell profile or an IDE setting gives you a different `target-cpu`
baseline than everyone else; your local replay then diverges, and it presents as
a determinism bug rather than as a configuration problem. That is a day gone.

## Commands

```bash
cargo build --locked --workspace
cargo test --locked --workspace             # unit + property tests
cargo test --locked --workspace --release   # saturation paths differ; run both

cargo xtask preflight                       # verify this machine's build environment
cargo xtask fingerprint                     # emit that environment as JSON
cargo xtask lint-determinism                # source rules, layering, dependency audit
cargo xtask lint-vocabulary                 # no "chunk" identifiers in mesh/voxel (say "section")
cargo xtask lint-ui-colours                 # no colour values in polytope-ui (use Theme tokens)
cargo xtask crossplat-verify --dir <artifacts>  # compare the platforms' M0 replay traces

cargo run -p polytope-client --release                      # the world, seed 42
cargo run -p polytope-client --release -- --seed 7 --radius 12
cargo run -p polytope-client --release -- --save saves/dev   # load that world, or start it
cargo run -p polytope-ui --example gallery                  # the widgets
cargo run -p polytope-worldtool --release                   # lists its commands; see its README

cargo run -p polytope-testsim -- record --seed 42 --ticks 10000 --out run.log
cargo run -p polytope-testsim -- replay --log run.log --verify
cargo run -p polytope-testsim -- hashes --log run.log > hashes.txt
```

In the client: click to capture the mouse (Esc frees it), WASD to walk, Space to jump, F
to toggle flying (Space up, left Shift down), Tab to switch between the player and a free
camera, F3 to show or hide the debug overlay. M (gamepad: north button) opens the material
picker and F2 (start) the save menu; both work by keyboard, gamepad or mouse, and Esc (east
button) closes them.

## Crate classes

Every workspace crate has exactly one class, declared in `CRATE_CLASSES` in
`xtask/src/lint.rs`; an unclassified crate fails the lint. No sim crate may reach a
presentation crate or the bridge, and `polytope-bridge` is the only crate that may reach
both sides. Source rules are then applied per file:

| Class | Crates | Rules |
|---|---|---|
| Sim | `polytope-fixed`, `polytope-field`, `polytope-rng`, `polytope-hash-derive`, `polytope-sim-core`, `polytope-testsim`, `polytope-voxel`, `polytope-worldgen`, `polytope-worldtool` | All, including the float ban. Dependency-audited. |
| Sim, strict `f64` | `polytope-f64`, `polytope-testsim/src/strict_f64` | All but the float ban; the libm rule tightens to method names. Dependency-audited. |
| Determinism-relevant | `polytope-netsim`, `polytope-store` | May use std; output must still reproduce across platforms. netsim's audit is deferred — see below. |
| Boundary | `polytope-bridge` | All, for now. The sole permitted sim↔presentation crossing. |
| Presentation | `polytope-mesh`, `polytope-ui`, `polytope-client` | None. Never authoritative. |
| Tooling | `xtask`, `polytope-benches` | None. The §9 budget is stated relative to `f64` and libm, so measuring it means calling both. Still may not cross sim↔presentation. |

### Open deferral: netsim and the dependency audit

`polytope-netsim` is excluded from the transitive dependency audit. This is a **named
deferral**, tracked in `.claude/VERIFICATION.md` §2.1 with an owner and a closing event,
and printed by the lint on every run. It is not an allow.

The audit finds 83 platform-libm call sites in netsim's dependency closure, all through
turmoil — `rand_distr` (65), `num-traits`, `rand`, and two in `tokio`'s scheduler
metrics. Turmoil never claims cross-platform bit-identity, only same-seed determinism,
and it uses `SmallRng`, which rand documents as non-portable.

Containment is structural: turmoil supplies the virtual clock and in-memory sockets and
nothing else, the entry points that hand the fault schedule to turmoil's own RNG are on
the lint's denylist, and fault schedules come from `polytope-rng`'s counter-based `SimRng`
as scripted events at declared ticks.

**PLAN.md G2 is the proof, not the audit.** Its acceptance already requires the same seed
to reproduce the same fault pattern on all three platforms — strictly stronger evidence
than a static scan. When G2 is green, the deferral closes. If G2 fails, the answer is to
replace turmoil, not to widen the deferral.

## Build environment

Three files define it, and all three are load-bearing:

- **`rust-toolchain.toml`** pins the exact compiler version. rustup installs it
  automatically on your first `cargo` command in this directory.
- **`.cargo/config.toml`** pins `-C target-cpu` per target, so the machine you
  build on cannot change the machine code.
- **`Cargo.toml` profiles** fix overflow-check behaviour per profile and force
  single-codegen-unit release builds.

`Cargo.lock` is committed and every CI invocation passes `--locked`. Dependency
versions are part of the determinism guarantee; a lock cargo is free to update on
the fly is a lock in name only.

### Rustflags precedence — the part that bites

Cargo picks exactly **one** source of rustflags. It does not merge them.

1. `CARGO_ENCODED_RUSTFLAGS` (environment) — wins over everything
2. `RUSTFLAGS` (environment)
3. `[target.<triple>].rustflags` in `.cargo/config.toml`
4. `[build].rustflags` in `.cargo/config.toml`

So setting either environment variable **replaces** the pinned target baseline
rather than adding to it, and a `[target.<triple>]` entry **replaces** `[build]`
rather than adding to it. `.cargo/config.toml` therefore has no `[build]`
section at all: it would be dead config on every target that is pinned and live
config on every target that is not. Every target gets its own explicit entry, and
`cargo xtask preflight` fails if a `[build]` section appears or if the host
triple has no entry of its own.

**Do not set `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS`.** CI asserts both are
unset before it runs anything; `preflight` asserts it locally.

Nothing here enables anything fast-math-like, and `-C target-feature=+fma` is
never set. Rust does not contract multiply-add on its own, so FMA can only enter
through an explicit `mul_add` call — which is banned outright — or through a
widened target feature set, which the pinned baseline prevents. `target-cpu` is
pinned to a fixed floor (`x86-64-v2`, `apple-m1`) rather than `native`: a runner
with AVX-512 and a laptop without it would otherwise autovectorize the same
source differently.

### Environment fingerprint

`cargo xtask fingerprint` emits the compiler version and commit, host triple,
configured `target-cpu`, the target features rustc *actually* resolved from it,
any rustflags overrides in the environment, the BLAKE3 hash of `Cargo.lock`, and
the CI runner image. Every CI job uploads one, and from phase F it travels
attached to that platform's replay hash stream.

When the cross-platform comparison fails, the first question is always *which
variable differed*. The fingerprint turns that from a day of bisecting into a
diff of two JSON files.

## Performance

`BENCHMARKS.md` holds the measured numbers against the `SPEC.md` §9 budget and the
verdict: the `Fx` multiply budget is met at 3.7× `f64`, the transcendental budget is
missed at 7.1–51.9× libm, and the analysis concludes the fixed-point approach does not
need revising. Reproduce with `cargo bench -p polytope-benches`.

## Transcendental reference tables

`crates/polytope-fixed/reference/` holds the ground truth C4's transcendentals
are measured against: raw fixed-point integers, one row per sample, computed
offline at 60 decimal digits with mpmath.

**They are never regenerated in CI.** If they were, a change to an
implementation and a change to its reference would arrive in the same commit and
the golden test would pass by construction. The tables move only when a person
decides they should, and the diff is reviewable because they are committed.

To regenerate:

```bash
python -m pip install mpmath==1.4.1
python crates/polytope-fixed/reference/generate.py
```

The script self-checks its landmarks before writing anything, so a broken run
leaves no tables behind. A re-run at the same precision is byte-identical, so
**for anything but a deliberate change the resulting diff must be empty** — if it
is not, find out why before committing.

A compiler upgrade is not a reason to regenerate. The tables come from mpmath
and are independent of rustc; if an upgrade makes a golden test fail, the
implementation changed and the reference did not.

## Toolchain upgrades

A compiler upgrade can change codegen and therefore can change numeric output.
It is a deliberate change, never a drive-by one, and it is the only kind of
change that gets its own procedure:

1. Open a branch that changes **only** `channel` in `rust-toolchain.toml`.
2. Run the full suite locally in both profiles: `cargo test --locked --workspace`
   and `cargo test --locked --workspace --release`.
3. Run `cargo xtask lint-determinism`. A new compiler version can change what the
   AST looks like; the lint's own fixtures must still classify correctly.
4. Let CI complete the three-platform replay gate. Compare the hash stream
   against the pre-upgrade stream, not just across the three platforms — an
   upgrade that changes output *identically everywhere* still changes output, and
   every recorded log and golden vector predating it is now suspect.
5. If the hash stream changed, stop. Find out which function changed and why
   before merging. "The new compiler is probably fine" is how a numeric
   regression enters a codebase for five years.
6. Record the old and new versions, and the hash-stream comparison result, in the
   merge commit message. The pre- and post-upgrade fingerprints are the diff to
   attach.

Regenerating transcendental reference tables is **not** part of an upgrade. Those
are computed offline at arbitrary precision and are independent of the compiler
(`PLAN.md` C3). If an upgrade makes a golden test fail, the implementation
changed — the reference did not.

## Bevy pin

**Bevy is pinned to exactly `0.19.1`** (`bevy = "=0.19.1"` in the root
`[workspace.dependencies]`, locked in `Cargo.lock`), default features. Only
`polytope-client` and `polytope-ui` depend on it. No sim, determinism-relevant or
boundary crate may reach Bevy, and the lint rejects it if one does. `polytope-bridge` holds the
std channels and the sim thread with no Bevy in it. The client wraps it.

Why 0.19.1 and not 0.20.x: Bevy 0.20 requires rustc 1.97.1, and the toolchain
is pinned to 1.95.0. Bumping the compiler only to get a newer renderer would
throw away the M0 cross-platform determinism evidence. 0.19.1 declares
`rust-version = 1.95.0`.

Because sim state never lives in Bevy's ECS (`SPEC.md` §11.1), a Bevy upgrade
is a presentation-only change. It still goes through its own branch:

1. Open a branch that changes **only** the `bevy` pin in the root `Cargo.toml`
   (plus any client code the API changes force).
2. `cargo update -p bevy --precise <new version>`. Check that the lock diff
   adds Bevy's tree and changes no version a sim or determinism-relevant crate
   uses: `cargo tree -p <sim crate> | grep -i bevy` must stay empty for each.
3. Check the new version's `rust-version` against `rust-toolchain.toml`. If it
   needs a newer compiler, stop: that is a toolchain upgrade (above) first.
4. Build and run the client on all three platforms. On Linux, compare Bevy's
   `docs/linux_dependencies.md` against the apt step in `.github/workflows/ci.yml`.
5. Run `cargo xtask lint-determinism` and let CI run every gate. A Bevy bump
   must not move a single hash; if one moves, something crossed the boundary.
6. From phase G, check `bevy_egui` compatibility and bump it in the same branch.
   The `bevy_egui` line for Bevy 0.19 is `0.42.x` (0.42.0 requires `bevy ^0.19`
   and rustc 1.95.0; 0.43 moves to Bevy 0.20).

## The replay gate

CI runs the same recorded input log on Linux x86-64, Windows x86-64 and macOS
aarch64, for **both** the fixed-point and the strict-`f64` variants of the toy
simulation, and compares per-tick state hashes byte for byte.

**If that gate goes red, fixing it is the only work that happens.** It is never
merged around, never marked flaky, and never given a tolerance. The entire value
of M0 is that this gate has never been green-washed; a tolerance added here to
unblock a Tuesday becomes a class of bug nobody can find in 2030.
