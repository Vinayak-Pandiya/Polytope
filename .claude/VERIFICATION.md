# Polytope M0 — Verification & Exit

Test plan, then the sign-off checklist that gates M1.

---

## 1. Test plan

### 1.1 Unit and property — `polytope-fixed`

| Test | Asserts |
|---|---|
| Round-trip conversion | `Fx → i64 → Fx` and integer/rational constructors preserve value |
| Ordering | `Fx` ordering matches rational ordering across the range |
| Additive identity / inverse | `a + 0 == a`, `a + (-a) == 0` |
| Multiplicative identity | `a * 1 == a` |
| Commutativity | `a + b == b + a`, `a * b == b * a` |
| Saturation boundaries | Operations at `MIN`/`MAX` saturate rather than wrap; no panic |
| Checked variants | `checked_*` returns `None` exactly where saturating clamps |
| Divide by zero | Returns signed saturation per spec; zero numerator returns zero; never panics |
| `FxAng` wrap | `wrapping_add` across the turn boundary is continuous |

Property tests use `proptest` with a **fixed seed** committed to the repo, so a failure
is reproducible. Do not use a random seed.

**Associativity is deliberately not tested** — fixed-point multiply is not associative
under rounding, and asserting it would be wrong. Document this in the crate docs so
nobody adds the test later.

### 1.2 Golden vectors — transcendentals

Compare `sin`, `cos`, `atan2`, `sqrt`, `exp`, `ln` against the committed reference
tables from PLAN C3.

- Full domain sweep at a fixed step, plus explicitly enumerated edge cases: zero, ±1,
  ±π/2, ±π, the largest and smallest representable magnitudes, and values immediately
  adjacent to each CORDIC iteration boundary.
- **Assert ≤ 2 ULP of `Fx`.** Not "approximately equal" — an absolute ULP bound.
- **Assert bit-identical results across the three platforms**, which is a stronger and
  more important claim than the accuracy bound.

### 1.3 Canonical tree hashing — `polytope-sim-core`

| Test | Asserts |
|---|---|
| Insertion-order independence | Building the same world by different insertion orders yields one root |
| Field-order stability | Reordering struct fields in source does not change the root unless the declared order changes |
| Sensitivity | Changing any single component value changes the tick root |
| Cross-platform | A fixture world produces an identical root on all three targets |
| **Inclusion proof** | An inclusion path for a single entity verifies against the root without rehashing the world |

The inclusion-proof test is what confirms the hash is genuinely tree-shaped rather than a
flat stream with a tree-shaped API. It is the property M8 depends on.

### 1.3b Strict `f64` determinism

Everything in §1.4 below, run against the `f64` variant of `polytope-testsim` as well as
the fixed-point one. Both hash streams must be bit-identical across all three platforms.

Additionally:

| Test | Asserts |
|---|---|
| Permitted-operation list | Only the `f64` operations documented in `SPEC.md` §4.5 appear in the `f64` variant |
| `sqrt` exactness | `f64::sqrt` produces identical bits on all three targets across a domain sweep |
| Dependency audit | No `mul_add` or libm transcendental in any dependency path of the `f64` variant |

### 1.4 Replay

- **Same-machine:** record 10,000 ticks, replay, assert per-tick hash equality.
- **Cross-platform:** the same recorded log replayed on all three targets, hash streams
  compared byte for byte. This is the gate.
- **Long-run:** 1,000,000 ticks nightly, checking for slow drift and saturation events
  that short runs miss.
- **Divergence diagnostic:** deliberately perturb one platform and confirm the tooling
  names the first divergent tick and the differing entities. A gate that fails without
  a usable diagnostic will be bypassed under pressure.

### 1.5 Determinism lint

Positive and negative fixtures for every rule in `SPEC.md` §8. A rule with no negative
fixture is untested and will drift.

### 1.6 Network harness

| Scenario | Asserts |
|---|---|
| Clean two-node exchange | Identical transcripts per seed, across platforms |
| Packet loss | Same seed reproduces the same loss pattern exactly |
| Latency variation | Deterministic per seed |
| Partition and heal | Deterministic per seed |
| Reordering | Deterministic per seed |
| No wall clock | Grep and lint confirm no `Instant::now` in the test path |

### 1.7 Nightly fuzz

Random input logs through record/replay, asserting hash stability. Failures file an
issue with the seed attached so they are reproducible on a developer machine.

### 1.8 Benchmarks

Criterion, against `SPEC.md` §9. Tracked over time; a regression greater than 20% fails
the build.

---

## 2. Exit criteria

M0 is complete when **every** line below is true. Partial completion does not unblock
M1 — the whole value of this milestone is that the guarantee is unconditional.

### Must be true

- [ ] **Three-platform bit-identical replay is green in CI** for a 10,000-tick run, for
      **both the fixed-point and the strict-`f64` variants**, and has been green for at
      least 10 consecutive merges.
- [ ] The cross-platform comparison job **blocks merge** and has been observed to
      correctly reject a deliberately-broken build.
- [ ] Divergence diagnostics name the first divergent tick and the differing entities.
- [ ] Every transcendental is within **2 ULP** of its reference table and **bit-identical
      across all three platforms**.
- [ ] The determinism lint has a positive and a negative fixture for every rule, blocks
      merge, and **no `allow` attribute anywhere in the workspace silences it**.
- [ ] Transitive dependency audit passes: no `mul_add`, no libm, in any sim-crate
      dependency path.
- [ ] `polytope-fixed` depends on nothing beyond `core`/`alloc` and the hash function.
- [ ] Canonical hashing is insertion-order independent, field-order stable, and
      **tree-shaped** — a single-entity inclusion path verifies against the root.
- [ ] The PRNG exposes **two derivation paths** with the provability class carried in the
      purpose tag, both bit-identical across platforms.
- [ ] Network harness is deterministic per seed across all fault classes and platforms.
- [ ] Nightly long-run (1M ticks) and fuzz jobs have run for **at least two weeks**
      without an unexplained failure.
- [ ] Toolchain is pinned to an exact version and the upgrade procedure is documented.
- [ ] Performance budget met, or a written analysis of the shortfall and its
      implications for M1.
- [ ] Both debug and release profiles pass the full suite.

### Explicitly not required

Voxels, rendering, Bevy, real physics, real networking, gameplay, any performance work
beyond the stated budget. If any of these exist in the repo at exit, they were scope
creep and should be reviewed for removal.

---

## 3. Sign-off

M0 exit requires three signatures, and each is a distinct kind of review:

| Role | Confirms |
|---|---|
| **Engine lead** | Exit criteria met; no known determinism gaps; the lint rule set is complete rather than merely passing |
| **Infrastructure / CI owner** | The gate genuinely blocks; artifacts are retained; the nightly jobs run and alert |
| **A developer who did not write M0** | Reproduced the cross-platform replay from a clean checkout on their own machine following only the README |

That third signature matters more than it looks. A determinism guarantee that only
reproduces on the author's setup is not a guarantee, and this is the cheapest possible
time to discover that.

## 4. If M0 slips

Two failure modes worth naming in advance, so they're recognized rather than
rationalized:

**Cross-platform equality proves harder than estimated.** Most likely cause is a
dependency doing something unexpected, or an aarch64/x86 difference in a path we
assumed was exact. This is *good news arriving early* — it is exactly what M0 exists to
find. Extend M0; do not proceed to M1 with a known divergence.

**The `f64` variant diverges and the fixed-point one doesn't.** Expect this to be the
harder of the two, and treat it as the most valuable result M0 can produce. It means the
M2 Rapier audit is a bigger job than estimated, and knowing that in month four rather
than month twenty is worth the whole milestone. Do not "solve" it by dropping the `f64`
variant — that converts a known problem into an unknown one.

**The lint is fighting the team.** If developers are routinely blocked by rules that
feel wrong, the rules may be wrong. Change them deliberately, with a written rationale
in `SPEC.md` §8. Do not accumulate `allow` attributes — that converts a hard guarantee
into a soft convention, which is worse than having neither because it looks safe.