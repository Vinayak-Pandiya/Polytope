# Polytope — M0 Foundation

The determinism foundation for the Polytope engine. It produces no game, no
graphics and no world. It produces one guarantee: **identical inputs yield
bit-identical outputs on every supported platform**, enforced in CI.

Start with `.claude/SPEC.md` (what), `.claude/PLAN.md` (in what order),
`.claude/VERIFICATION.md` (when it is done) and `.claude/PROJECT.md` (why the
shape is what it is).

## Layout

| Path | Contents |
|---|---|
| `crates/polytope-fixed` | `Fx`, `FxSmall`, `FxAng`; transcendentals; counter-based PRNG. `no_std`. |
| `crates/polytope-sim-core` | Tick loop, entity storage, canonical tree hashing. `no_std` + `alloc`. |
| `crates/polytope-netsim` | Turmoil-based deterministic network harness. |
| `crates/polytope-testsim` | Toy simulation, fixed-point and strict-`f64` variants, used only as a subject for the harness. |
| `xtask` | Determinism lint, cross-platform hash comparison, build-environment tooling. |

## First thing to run on a new machine

```bash
cargo xtask preflight
```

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
cargo xtask crossplat-verify                # not implemented yet -- PLAN.md F2

cargo run -p polytope-testsim -- record --seed 42 --ticks 10000 --out run.log
cargo run -p polytope-testsim -- replay --log run.log --verify
cargo run -p polytope-testsim -- hashes --log run.log > hashes.txt
```

`crossplat-verify` **exits 1** until PLAN.md F2 lands. That is deliberate: a
placeholder that exits 0 is the dangerous one, because someone enables the CI
step to see whether it works, gets a green check from a command with no body, and
the green-washing is now in CI history looking like coverage. A check that cannot
fail is worse than no check, since the absence of a check is visible and a check
that always passes is not.

## Known open finding — the lint is red, correctly

`cargo xtask lint-determinism` currently **fails on a clean checkout**, and the
finding is real rather than a lint bug.

The transitive dependency audit (PLAN.md B2) reports 83 sites where a dependency
of `polytope-netsim` calls platform libm on `f64`:

| Package | Reached by | What |
|---|---|---|
| `rand_distr` | `polytope-netsim → turmoil → rand_distr` | 65 `.ln()` / `.exp()` / `.powf()` sites in the distributions |
| `num-traits` | `… → rand_distr → num-traits` | `mul_add`, and a declared `libm` dependency |
| `rand` | `polytope-netsim → turmoil → rand` | weighted sampling in `seq/index.rs` |
| `tokio` | `polytope-netsim → tokio` | two `.powf()` in scheduler metrics |

`polytope-fixed`, `polytope-sim-core` and `polytope-testsim` are clean. Every
offender arrives through the network harness.

This bears directly on PLAN.md G2 and G3, which require that the same seed
reproduces the same fault pattern *on all three platforms*. Latency and loss
sampled through `rand_distr`'s float math is not obviously bit-reproducible
across platform libm implementations.

The lint is deliberately **not wired into CI** while this is open. Turning it on
now would make every push red, and that pressure is precisely how a tolerance
gets added; turning it on with the finding suppressed would be the green-washing
this milestone exists to prevent. The decision on netsim's dependencies is what
unblocks PLAN.md B3.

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

## The replay gate

CI runs the same recorded input log on Linux x86-64, Windows x86-64 and macOS
aarch64, for **both** the fixed-point and the strict-`f64` variants of the toy
simulation, and compares per-tick state hashes byte for byte.

**If that gate goes red, fixing it is the only work that happens.** It is never
merged around, never marked flaky, and never given a tolerance. The entire value
of M0 is that this gate has never been green-washed; a tolerance added here to
unblock a Tuesday becomes a class of bug nobody can find in 2030.
