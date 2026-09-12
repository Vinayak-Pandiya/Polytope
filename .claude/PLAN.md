# Polytope M0 — Plan

Ordered tasks. Each has its own acceptance criterion; do not proceed past a task whose
acceptance is unmet. Estimated 14–16 weeks.

Tasks within a phase may be parallelized across developers. Phases are ordered by
dependency.

---

## Phase A — Repo and toolchain (weeks 1–2)

**A1. Workspace skeleton**
Cargo workspace with the five crates from `SPEC.md` §2, each empty but with correct
dependency edges declared. `polytope-fixed` and `polytope-field` depend on nothing;
BLAKE3 belongs to `polytope-sim-core` alone (see `SPEC.md` §2).
→ *Accept:* `cargo build --workspace` succeeds; dependency graph matches the spec.

**A2. Toolchain pin**
`rust-toolchain.toml` with an exact version. Document the upgrade procedure in the repo
README: upgrades require a full cross-platform replay verification before merge.
→ *Accept:* CI fails if the pinned toolchain is not used.

**A3. Codegen policy**
Workspace `Cargo.toml` profile settings and per-crate `RUSTFLAGS` documented and
applied. No fast-math equivalents, no `+fma` on sim crates, `opt-level` chosen and
justified for both profiles.
→ *Accept:* policy documented in `SPEC.md` §7 and enforced in CI config.

**A4. CI matrix**
Three-target build and test on every push: Linux x86-64, Windows x86-64, macOS
aarch64. Both debug and release.
→ *Accept:* all six jobs green on an empty workspace.

---

## Phase B — Determinism lint (weeks 2–6, parallel with C)

**B1. Lint harness**
`xtask lint-determinism` walks the sim crates' source and fails on the rules in
`SPEC.md` §8. Syn-based AST inspection, not grep — grep produces false negatives on
formatting and false positives in comments.
→ *Accept:* each rule has a positive and negative fixture in `xtask/fixtures/`, and the
lint correctly classifies all of them.

**B2. Dependency audit**
Extend the lint to scan transitive dependencies for `mul_add` and libm usage, reporting
the path to any offender.
→ *Accept:* the audit flags a deliberately-added test dependency that uses `mul_add`.

**B3. Wire into CI**
Lint runs on every push and blocks merge.
→ *Accept:* a PR introducing `let x: f64` into a sim crate is rejected by CI.

---

## Phase C — `polytope-fixed` (weeks 4–12)

**C1. Core types**
`Fx`, `FxSmall`, `FxAng` with construction, conversion, comparison, and Display for
debugging (Display must not use floats — render as a decimal string from the integer
representation).
→ *Accept:* round-trip conversion tests; ordering tests; no float in the crate.

**C2. Arithmetic**
Add, subtract, multiply, divide, negate, abs, min, max, clamp. Saturating by default,
`checked_*` variants, `FxAng::wrapping_add`. Divide-by-zero per `SPEC.md` §4.2.
→ *Accept:* property tests for identities and commutativity where they hold;
boundary tests at `MIN`/`MAX`; divide-by-zero returns the specified value on all three
platforms.

**C3. Reference vector generation**
An offline script (Python + `mpmath`, or Rust + `rug`) that emits high-precision
reference tables for `sin`, `cos`, `atan2`, `sqrt`, `exp`, `ln` across their domains,
including edge cases and denormal-equivalent boundaries. Committed to the repo.
→ *Accept:* tables committed with the generating script and a documented regeneration
procedure. The script is never run in CI.

**C4. Transcendentals**
Implement per `SPEC.md` §4.3. Fixed iteration counts. No convergence loops.
→ *Accept:* every function within 2 ULP of its reference table across the full domain,
on all three platforms, with identical bit patterns everywhere.

**C5. PRNG — two derivation paths**
Counter-based derivation per `SPEC.md` §4.4. `SimRng::roll(world_seed, tick, entity,
purpose)` where the purpose tag is mandatory and **carries a provability class**:
`Provable` routes through Poseidon over Goldilocks, `Bulk` through splitmix64.
→ *Accept:* identical output across platforms for both paths; the class is visible at
every call site and greppable; statistical smoke test (chi-square uniformity, no
correlation between adjacent purpose tags); no state.

**C7. `f64` strict-determinism utilities**
Whatever `f64` sim code needs that cannot come from libm — fixed-iteration equivalents
sharing `polytope-fixed`'s reference tables. `sqrt` uses the intrinsic (IEEE-exact).
→ *Accept:* bit-identical across all three platforms; documented list of which `f64`
operations are permitted and why.

**C6. Benchmarks**
Criterion benchmarks against the §9 budget.
→ *Accept:* budget met, or a written analysis of why not and what it implies for M1.

---

## Phase D — `polytope-sim-core` (weeks 8–14)

**D1. Entity storage**
Stable u64 IDs, generation counters, dense component storage with a sorted-ID iteration
API. The *only* iteration API exposed is the sorted one.
→ *Accept:* insertion order does not affect iteration order; spawn/despawn cycles do not
reuse an ID with a stale generation.

**D2. Canonical tree hashing**
Derive macro producing a fixed field order. **Tree-shaped** per `SPEC.md` §5: entity →
leaf, chunk → subtree, world → root. One notional chunk at M0, structured anyway.
→ *Accept:* reordering struct fields in source changes the hash only if the declared
order changes; identical roots across platforms for a fixture world; an inclusion path
for a single entity can be produced and verified against the root.

**D3. Tick loop**
Fixed 30 Hz, static system order, input log consumption with one entry per tick.
→ *Accept:* a missing log entry produces a replay error, not a silent no-op.

**D4. Record / replay**
Record captures `(seed, input log)`. Replay drives the same sim and emits a per-tick
hash stream.
→ *Accept:* record then replay on the same machine yields identical hash streams for
10,000 ticks.

---

## Phase E — `polytope-testsim` (weeks 10–14)

**E1. Toy simulation — fixed-point variant**
512 bodies, `Fx` positions and velocities, constant gravity, elastic collision against
AABB walls and pairwise, fixed solver iteration count, deterministic pair ordering.
Under ~1000 lines. It is a fixture, not a physics engine.
→ *Accept:* runs 10,000 ticks without saturation events; produces a stable hash stream.

**E1b. Toy simulation — strict-`f64` variant**
The same simulation on `f64`, under the §4.5 rules. Same structure, same solver, same
ordering — only the numeric type differs, so a divergence isolates to numerics rather
than logic.
→ *Accept:* runs 10,000 ticks; produces a stable hash stream; **passes the same
three-platform bit-identical gate as the fixed-point variant.**

*This variant is the rehearsal for the M2 Rapier audit. Treat a divergence here as a
finding about float determinism in practice, not as a bug in the fixture.*

**E2. CLI**
`record`, `replay --verify`, `hashes` subcommands per `CLAUDE.md`.
→ *Accept:* commands behave as documented.

---

## Phase F — Cross-platform gate (weeks 12–16)

**F1. Hash artifact publication**
Each CI platform job records a run and uploads its hash stream as an artifact.
→ *Accept:* three artifacts produced per push.

**F2. Comparison job**
`xtask crossplat-verify` downloads all three and compares byte for byte, reporting the
first divergent tick and the entities that differ.
→ *Accept:* comparison job green; deliberately perturbing one platform's build produces
a clear diagnostic naming the tick and entity.

**F3. Make the gate blocking**
The comparison job blocks merge. Document in `CLAUDE.md` that it is never bypassed.
→ *Accept:* a PR that breaks cross-platform equality cannot merge.

---

## Phase G — `polytope-netsim` (weeks 12–16)

**G1. Turmoil harness**
Virtual clock driving the sim tick, seeded RNG, in-memory sockets. No `Instant::now`
anywhere in the test path.
→ *Accept:* a two-node scenario produces identical transcripts across runs and platforms
for a given seed.

**G2. Fault injection**
Configurable loss, latency distribution, partition, and reordering, all seed-driven.
→ *Accept:* the same seed reproduces the same fault pattern exactly; different seeds
produce different patterns.

**G3. Scenario suite**
Two nodes exchanging per-tick commitments under each fault class.
→ *Accept:* every scenario is deterministic per seed on all three platforms.

---

## Phase H — Nightly fuzz (week 14 onward, continuous)

**H1. Replay fuzz**
Nightly job generating random input logs, running record/replay, asserting hash
stability.
→ *Accept:* job runs nightly; any failure files an issue automatically with the seed
attached.

---

## Parallel, not part of M0

Start **Vivarium** (see the separate project kit) at week 1. It answers a
taste-and-iteration question that cannot be compressed later and is on the critical
path for M3. It does not depend on anything M0 produces.