# Polytope M0 — Foundation

**Specification and problem statement.** Derived from engine spec v1.0 §2 and §22.

---

## 1. Problem statement

Polytope's networking, verification, and dispute-resolution design all rest on one
assumption: **two clients given the same inputs compute the same outputs, bit for bit,
on different hardware and operating systems.**

If that assumption fails, the consequences are not graceful degradation. They are:

- A falling tree lands differently on two clients, both submit valid proofs, and the
  arbiter must re-simulate — which is exactly the cost the architecture exists to avoid.
- Bisection fraud proofs cannot terminate, because re-running the disputed tick on the
  arbiter's hardware produces a third answer.
- Honest players are convicted of cheating because their CPU rounds differently.

Nondeterminism is also uniquely difficult to retrofit. It enters through hundreds of
small paths — a hash map iteration here, a `sin` call there, a parallel reduction
somewhere else — and each is invisible in isolation. By the time a desync is observed
in a live world, the cause is buried under years of code and cannot be bisected.

**M0 exists to make determinism a CI-enforced property before there is any world to be
nondeterministic about.** It builds the numeric primitives, the state-hashing
convention, the replay harness, and the lint that together make violations impossible
to merge.

## 2. Scope

Four crates and a CI configuration.

| Crate | Contents |
|---|---|
| `polytope-fixed` | `Fx`, `FxSmall`, `FxAng`; CORDIC/polynomial transcendentals; counter-based PRNG |
| `polytope-sim-core` | Fixed-rate tick loop, entity storage with stable IDs, canonical state hashing |
| `polytope-netsim` | Turmoil-based deterministic network harness with fault injection |
| `polytope-testsim` | Toy bouncing-body simulation in **two variants — fixed-point and strict-`f64`** — used only as a subject for the harness |
| `xtask` | Determinism lint, cross-platform hash comparison |

## 3. Non-goals

Explicitly not in M0, and not to be added opportunistically:

Voxels · rendering · Bevy integration · real physics · real networking · gameplay ·
schema · proofs · Plonky2 · SIMD optimization · performance work beyond meeting the
stated budget.

`polytope-testsim` is a test fixture, not a prototype of the physics engine. Each
variant should stay under ~500 lines and be boring.

**Both variants are required.** Spec v1.0 §2 puts the physics domain on strict IEEE
`f64`, with fixed-point reserved for values entering circuits. If M0 only exercises
fixed-point, cross-platform `f64` determinism goes untested until the Rapier fork at M2 —
which is exactly the late discovery M0 exists to prevent. The `f64` variant is also the
rehearsal for that audit: it teaches the team what actually breaks float determinism, on
code they wrote, before they meet it in code they didn't.

## 4. Numeric specification

### 4.1 Types

| Type | Repr | Fractional bits | Range | Resolution |
|---|---|---|---|---|
| `Fx` | `i64` | 32 | ±2.147 × 10⁹ | 2.33 × 10⁻¹⁰ |
| `FxSmall` | `i32` | 16 | ±32,768 | 1.53 × 10⁻⁵ |
| `FxAng` | `i32` | full `i32` range = one turn | wraps | 2π / 2³² rad |

`Fx` is world space. `FxSmall` is stats, ratios, normalized values, gene values.
`FxAng` wraps for free on `wrapping_add`, so no modulo is ever needed for angles.

### 4.2 Arithmetic policy

- **Multiply:** `((a as i128 * b as i128) >> 32) as i64`, saturating on narrow.
- **Divide:** `(((a as i128) << 32) / (b as i128)) as i64`, saturating on narrow.
- **Divide by zero:** returns saturated `MAX` or `MIN` by sign of the numerator; zero
  numerator returns zero. **Never panics.** A panic in a sim tick is a worse failure
  than a saturated value, and both are deterministic.
- **Overflow:** saturating by default. `checked_*` variants exist for call sites that
  want to detect it. **Wrapping is forbidden** except on `FxAng`.
- Saturation is deterministic and therefore safe. This is the reason it is the default.

### 4.3 Transcendentals

All in-repo. Fixed iteration counts — never convergence-threshold loops, which are
input-dependent and therefore a divergence risk.

| Function | Method | Iterations |
|---|---|---|
| `sin`, `cos` | CORDIC rotation mode | 32 |
| `atan2` | CORDIC vectoring mode | 32 |
| `sqrt` | Integer bit-by-bit or Newton with fixed count | 32 |
| `exp` | Range reduction + fixed-degree Horner polynomial | degree fixed at compile time |
| `ln` | Bit-scan for exponent + fixed-degree Horner on mantissa | degree fixed at compile time |

**Accuracy target:** ≤ 2 ULP of `Fx` against reference values computed offline at
arbitrary precision. Reference tables are generated once, checked into the repo, and
never regenerated on a developer machine.

`exp` and `ln` use polynomials rather than hyperbolic CORDIC deliberately —
hyperbolic CORDIC needs repeated iterations for convergence, which complicates the
fixed-count guarantee for no benefit.

### 4.4 Randomness

Counter-based, stateless, O(1) per call.

```
seed  = splitmix64(hash64(world_seed, tick, entity_id, purpose_tag))
value = splitmix64(seed)
```

`purpose_tag` is a compile-time constant per call site, so two different rolls on the
same entity in the same tick never collide. There is no RNG state, no stream, no
`thread_rng`, and no advancement order to get wrong.

Gameplay randomness does not need cryptographic quality. Cryptographic randomness is a
separate concern and does not belong in the sim domain.

**Two derivation paths, chosen per call site.** Some rolls must be provable in-circuit at
M8; most never will be. Plonky2's native hash is Poseidon over Goldilocks, and BLAKE3
in-circuit is brutally expensive — so a single hash for both jobs forces a rewrite of
every call site later.

| Class | Hash | Used for |
|---|---|---|
| `Provable` | Poseidon over Goldilocks | Loot, craft resolution, drop tables |
| `Bulk` | splitmix64 | Ecosystem wandering, cosmetic variation, anything verified by recomputation |

**The `purpose` tag carries the provability class**, so the choice is explicit at every
call site and auditable by grep. Declaring this now is far cheaper than retrofitting the
distinction across a codebase.

### 4.5 Strict `f64` determinism

The physics domain runs on `f64`. IEEE-754 specifies add, subtract, multiply, divide and
square root exactly, and every conforming implementation rounds them identically — so
`f64` is bit-deterministic across platforms *provided* nothing in the toolchain or
dependency tree reassociates, contracts, or substitutes.

Rules for `f64` sim code, identical in spirit to the fixed-point rules:

- No `mul_add`. Rust does not contract FMA by default, so it enters only via explicit
  calls or a dependency.
- No `-C target-feature=+fma` on sim crates, and no autovectorized reduction over float
  loops.
- No platform libm transcendentals. `sqrt` is IEEE-exact and may use the intrinsic;
  everything else comes from `polytope-fixed`'s tables or a fixed-iteration `f64`
  equivalent.
- Deterministic operation and iteration order, as everywhere else.

`sqrt` is the one exception to the no-intrinsics rule, and it is exact by the standard
rather than by convention.

### 4.6 Prefer squared magnitudes

Movement-bound verification at M8 compares distance against `v_max × Δt`. Comparing
*squared* distances against `(v_max × Δt)²` is equivalent and needs no square root, and
square root is expensive to arithmetize in a circuit.

Establish squared-magnitude comparison as the idiom in M0's APIs. It costs nothing now
and keeps the M8 circuit small.

## 5. State hashing

The replay gate compares hashes, so the hash must be canonical or the gate is
meaningless. It must also be **tree-shaped**, not a flat stream.

A flat hash over all entities is the obvious implementation and works perfectly for
replay comparison. It is useless at M8, where commitments require proving *one entity's*
inclusion without rehashing the world. Structuring it as a tree now costs almost nothing
and means the M0 state hash *becomes* the M8 state Merkle root rather than being replaced
by it. At M0 there is one chunk and it is notional; structure it anyway.

- Shape: entity → leaf, chunk → subtree, world → root.
- Hash function: BLAKE3. **State hashing only** — never for randomness derivation, see
  §4.4.
- Entities are hashed in **ascending stable-ID order**, never storage order.
- Each entity's components are hashed in a **fixed, declared field order**, defined by
  a derive macro, not by struct layout.
- All values are hashed as little-endian raw integers. No `Debug` formatting, no
  floats, no serde.
- The per-tick hash covers: tick number, entity count, and every entity's component
  data. Nothing derived, nothing cached.

## 6. Tick loop

- Fixed 30 Hz. No variable timestep, no accumulator drift.
- Systems run in a **declared static order**. No dynamic scheduling, no dependency
  graph inference, in M0.
- One input log entry per tick, even if empty. Missing entries are a replay error, not
  a no-op.

## 7. Toolchain

- `rust-toolchain.toml` pins an exact version. **Pinned, not floating.** Toolchain
  upgrades are a deliberate, tested change.
- No `-ffast-math` equivalent, no `-C target-feature=+fma` on sim crates.
- **`-C target-cpu` is pinned per target** in `.cargo/config.toml` to a fixed floor —
  `x86-64-v2` on both x86-64 targets, `apple-m1` on aarch64. Never `native`. The
  requirement is that it is *fixed*, not that it is minimal: a runner with AVX-512 and a
  developer machine without it autovectorize the same source differently.
- **Rustflags do not merge — they replace.** Cargo picks exactly one source, in
  precedence order: `CARGO_ENCODED_RUSTFLAGS`, then `RUSTFLAGS`, then
  `[target.<triple>].rustflags`, then `[build].rustflags`. So either environment
  variable silently unpins the baseline above, and a `[target.<triple>]` entry
  discards `[build]` entirely. There is therefore **no `[build]` section**; every
  target carries its own explicit entry.
- `cargo xtask preflight` asserts all of the above on a developer machine, and CI runs
  the same command. The environment variables are the likelier hazard locally than in
  CI — one set in a shell profile diverges that developer's replay and presents as a
  determinism bug rather than as a configuration problem.
- `Cargo.lock` is committed and every CI invocation passes `--locked`. Dependency
  versions are part of the guarantee.
- Every replay artifact carries an **environment fingerprint** — compiler version and
  commit, host triple, configured `target-cpu`, the target features rustc actually
  resolved, rustflags overrides present in the environment, `Cargo.lock` hash, and CI
  runner image. When the cross-platform comparison fails, the first question is which
  variable differed; the fingerprint answers it by diff instead of by bisection.
- CI matrix: `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`,
  `aarch64-apple-darwin`. Runner labels are pinned to specific image versions rather
  than `*-latest`; GitHub-hosted runners cannot be pinned by digest, so the fingerprint's
  recorded `ImageVersion` is what makes an image change visible.
- Both `debug` and `release` profiles tested — checked-arithmetic behaviour differs.

## 8. Determinism lint

### 8.1 Crate classes

Rules apply per file, by the class of the crate (or subtree) it belongs to. Three
classes, because two were not enough:

| Class | Crates | Rules |
|---|---|---|
| **Sim** | `polytope-fixed`, `polytope-sim-core`, `polytope-testsim` | All of them, including the float ban. Dependency-audited. |
| **Strict `f64`** | `polytope-testsim/src/strict_f64` (§4.5, PLAN E1b) | All but the float ban; the libm rule tightens to method-name matching, since the absence of a float can no longer rule a call out. Dependency-audited. |
| **Determinism-relevant** | `polytope-netsim` | Same rules as strict `f64`. May use `std` and floats — turmoil and tokio require both — but its transcripts must still be reproducible across all three platforms. |
| **Presentation** | none yet | No rules. Must never appear in a sim crate's dependency graph. |

`polytope-netsim` is neither a sim crate nor a presentation crate, and forcing it into
either was the wrong answer: exempting it wholesale loses the rules that do apply, and
calling it a sim crate means suppressing the consequences. The class is explicit
instead.

### 8.2 Rules

`cargo xtask lint-determinism` fails the build on:

| Rule | Detects |
|---|---|
| No float types | `f32`, `f64` in signatures, fields, locals, literals |
| No FMA | `mul_add` calls |
| No libm | `f64::sin` and family, `libm` dependency edge |
| No hash iteration | `.iter()`, `.keys()`, `.values()`, `for` over `HashMap`/`HashSet` |
| No unordered reduction | `rayon::reduce`, `par_iter().sum()` and similar |
| No wall clock | `Instant::now`, `SystemTime` |
| No global RNG | `thread_rng`, `random()` |
| Layering | any dependency edge from a sim crate to a presentation crate, and any internal edge not declared in §2 |
| No nondeterministic API | library entry points that hand a schedule to the library's own RNG (the turmoil denylist; determinism-relevant crates) |

**The hash rule bans the containers, not just iteration over them.** Detecting
iteration needs type inference; guessing fails toward false negatives, which is the
dangerous direction. A `HashMap` that is never iterated also buys nothing over a
`BTreeMap` here. Deliberate tightening, recorded here per the paragraph below.

Plus a transitive dependency audit for `mul_add` and libm usage in the normal-dependency
closure. A dependency that calls `mul_add` internally breaks determinism just as
thoroughly as we would.

**The audit is symbol-level, not crate-level.** "Depends on `num-traits`" is not the
hazard; "calls a platform transcendental" is — `num-traits` doing basic IEEE float
arithmetic is exactly reproducible and fine. A crate-level denylist would keep producing
findings a reader must dismiss, and false positives are the mechanism by which a gate
eventually earns a blanket allow. Findings name the symbol and the call site.

Bare `log` is excluded from the transcendental set: it collides with `log::Log::log` and
flagged `tracing` for calls touching no float. `log2` and `log10` are unambiguous and
stay.

Crates may be excluded from the audit only as a **named deferral** with an owner and a
closing event, recorded in `VERIFICATION.md` §2.1 and printed by the lint on every run.
Never as a silent exemption.

**Allow attributes are not permitted to silence these.** If a rule is wrong, change the
rule deliberately and document why.

## 9. Performance budget

Not a performance milestone, but the numbers must not be absurd:

- `Fx` multiply within 5× of `f64` multiply.
- Transcendentals within 3× of libm equivalents.
- `polytope-testsim` at 512 bodies sustains ≥ 1000 ticks/second single-threaded on the
  reference machine.

If these are badly missed, the fixed-point approach needs review before M1 builds on it.