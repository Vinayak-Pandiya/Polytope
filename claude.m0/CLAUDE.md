# CLAUDE.md — Polytope M0 Foundation

Operating instructions for Claude Code on this repository. Read `PROJECT.md`for full project info and `SPEC.md` for what
we're building and `PLAN.md` for the ordered task list.

## What this repo is

The determinism foundation for the Polytope engine. Nine crates plus CI. It produces
no game, no graphics, and no world. It produces a **provable guarantee**: identical
inputs yield bit-identical outputs on every supported platform.

Every system built after M0 inherits these properties. A defect here is invisible for
years and then surfaces as an unreproducible desync or a false cheat conviction.

## Commands

```bash
cargo xtask preflight                  # verify this machine's build environment first
cargo test --workspace                 # unit + property tests
cargo test --workspace --release       # saturation paths differ; run both
cargo run -p polytope-testsim -- record --seed 42 --ticks 10000 --out run.log
cargo run -p polytope-testsim -- replay --log run.log --verify
cargo run -p polytope-testsim -- hashes --log run.log > hashes.txt
cargo run -p polytope-testsim -- trace --log run.log --out trace.bin --label $TRIPLE
cargo xtask lint-determinism           # the determinism lint (see below)
cargo xtask crossplat-verify --dir artifacts   # the cross-platform gate (F2)
cargo xtask fingerprint                # build environment as JSON, attached to artifacts
```

Every `xtask` command is implemented. If one is ever stubbed again, make it exit
non-zero: a placeholder gate must fail loudly, because one that exits 0 puts a
meaningless green check into CI history where it looks like coverage.

`cargo bench -p polytope-benches` measures the SPEC 9 budget; results and verdict are in
`BENCHMARKS.md`.

## Crate layout and dependency rules

```
polytope-fixed      Fx / FxSmall / FxAng, transcendentals.          deps: none
polytope-field      Goldilocks + Poseidon, transcribed from Plonky2. deps: none
polytope-rng        SimRng, Provable and Bulk derivation paths.     deps: -fixed, -field
polytope-f64        Strict-IEEE f64 transcendentals (SPEC 4.5).     deps: none
polytope-hash-derive #[derive(CanonicalHash)], declared field order. proc-macro
polytope-sim-core   Tick loop, entity storage, tree state hashing.  deps: -fixed, -rng, -hash-derive, blake3
polytope-netsim     Turmoil-based deterministic network harness.
polytope-testsim    Toy sim (bouncing bodies) used only as a subject for the harness.
polytope-benches    Criterion benchmarks against SPEC 9.           tooling, not linted
xtask               Lint and verification tooling.
```

`polytope-fixed` and `polytope-field` must stay dependency-free. They are the base of
everything; every dependency added there is a determinism risk we inherit forever. The
lint enforces the exact external dependency set of every foundation crate.

`crates/polytope-field-tests` is **not** a workspace member. It is the Plonky2 oracle
that generates `polytope-field`'s golden vectors, runs on its own pinned nightly, and is
run by hand — never in CI.

## Invariants — never violate these

1. **No `f32` or `f64` anywhere in `polytope-fixed`, `-field`, `-rng`, `-sim-core`, or the
   fixed-point half of `-testsim`.** `polytope-f64` and `-testsim/src/strict_f64` are the
   two places floats are legal, and there only the operations in `SPEC.md` §4.5 are.
   Not in tests, not in debug output, not "temporarily". The lint enforces it; do not
   add allow attributes to get around it.
2. **No `mul_add`.** Rust defaults to strict IEEE with no FMA contraction, so fused
   multiply-add only enters through explicit calls. Never call it.
3. **No platform libm.** Fixed-point transcendentals come from `polytope-fixed`, `f64`
   ones from `polytope-f64`. Never `f64::sin`, never a `libm` crate. `f64::sqrt` is the
   single exception, because IEEE-754 specifies it exactly.
4. **No `HashMap` or `HashSet` iteration.** `BTreeMap`, `BTreeSet`, or index-ordered
   `Vec`. Construction is fine; iteration order is not.
5. **No unordered parallel reduction.** If you parallelize, partition deterministically
   and merge in fixed index order. `rayon`'s `reduce` is forbidden in sim crates.
6. **No wrapping arithmetic in `Fx`.** Saturating is the default and is deterministic.
   Wrapping silently produces wrong physics. Checked variants exist for call sites that
   want to detect it.
7. **Entity iteration is by stable sorted ID**, never storage order.
8. **All randomness is counter-derived**, seeded `hash(world_seed, tick, entity_id,
   purpose)`. There is no global RNG and no `thread_rng`.

## The replay gate is sacred

CI runs the same recorded input log on three platforms and compares per-tick state
hashes byte for byte. **If that gate goes red, fixing it is the only work that
happens.** Do not merge around it, do not mark it flaky, do not add a tolerance.

The entire value of M0 is that this gate has never been green-washed. A tolerance
added here to unblock a Tuesday becomes a class of bug nobody can find in 2030.

### How it runs

Each platform's release job records a 10,000-tick run **of both variants**,
traces them, and uploads `trace-<triple>-fixed.bin` and `trace-<triple>-f64.bin`
next to its environment fingerprint (PLAN.md F1). The `cross-platform replay
gate` job downloads all six and runs `cargo xtask crossplat-verify --dir
artifacts --expect-platforms 3` (F2), which compares each variant separately.

Both variants are gated because `VERIFICATION.md`'s exit criteria require it.
E1b exists specifically to catch float divergence before the M2 Rapier audit, so
leaving it out of the gate would remove the reason it was written.

The trace carries a per-entity digest for every tick, not only the world root, so
a failure names the first divergent tick **and the entities that differ on it**,
and diffs the fingerprints to answer "which variable differed" (`SPEC.md` §7).
That is deliberate: a gate whose failure costs a day of bisection is a gate
someone eventually argues their way around.

### It must block merge, and that part is not in this repository

The `cross-platform replay gate` job has to be a **required status check** in the
repository's branch protection rules. That is server-side configuration and
cannot be committed, so it is written down here instead:

- Required checks: `cross-platform replay gate`, `fmt + clippy`, and all six
  `test` matrix jobs.
- Never enable "allow administrators to bypass".
- If the gate is failing and a change is urgent, the change waits. There is no
  second answer to this.

A gate that runs but does not block is a gate that gets merged past, and it is
worse than no gate because the repository looks protected.

## Working style

- **Small commits, each with a test.** A commit that changes numeric behaviour without
  a test that would have caught the change is not acceptable.
- **Golden vectors over hand-computed expectations.** Transcendental tests compare
  against checked-in reference tables generated offline at high precision. Do not
  compute expected values inline with floats.
- **Property tests for algebra, golden tests for accuracy.** Both.
- When you change anything in `polytope-fixed`, re-run the cross-platform job before
  moving on. Numeric changes are the highest-risk edits in this repo.
- If a task in `PLAN.md` seems to require breaking an invariant, stop and say so.
  That is a specification problem, not an implementation problem.

## Things that are out of scope

Voxels. Rendering. Bevy. Physics beyond the toy sim. Real networking. Gameplay.
Fixed-point SIMD optimization. If you find yourself building any of these, stop.

M0 is deliberately small. Its exit criteria are in `VERIFICATION.md` and nothing else
counts as progress.

## Gotchas

- `i128` intermediates are required for `Fx` multiply and divide. They are slower than
  `f64` multiply by roughly 3–5× — measured at 3.7×, inside the SPEC 9 budget. That cost
  is accepted; do not optimize it away with float paths.
- The `Fx` transcendentals are 7–52× libm and that is *accepted*, with the analysis in
  `BENCHMARKS.md`. Do not "fix" it by calling libm. If a profile shows them hot, the `f64`
  domain should be calling `polytope-f64`, which is 1–3.4× libm.
- Debug and release builds differ in overflow behaviour for the checked variants. Run
  the test suite in both profiles.
- `FxAng` uses the full `i32` range as one turn, so angle wrap is free via
  `wrapping_add`. This is the one place wrapping is correct and intended.
- Turmoil's virtual clock must drive the sim tick, not wall time. Any `Instant::now()`
  in test paths is a bug.