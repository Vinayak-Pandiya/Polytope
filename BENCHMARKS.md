# Performance budget — measured

`SPEC.md` §9 states three numbers. This is what they measure at, and what the one
that is missed implies for M1. PLAN.md C6's acceptance is "budget met, or a
written analysis of why not"; this is the analysis.

Reproduce with `cargo bench -p polytope-benches`.

## Reference machine

| | |
|---|---|
| CPU | AMD Zen 2 (family 23 model 96), 16 logical cores |
| Target | `x86_64-pc-windows-msvc`, `-C target-cpu=x86-64-v2` |
| Toolchain | rustc 1.95.0, `bench` profile (`lto = "thin"`, `codegen-units = 1`) |
| Harness | Criterion, default sampling; medians below |

Numbers are per operation, from loops over 1024 committed inputs (512 pairs for
the two-argument cases), so they include loop and indexing overhead.

## Results

| Operation | `Fx` | `polytope-f64` | libm | `Fx` / libm | `f64` / libm |
|---|---|---|---|---|---|
| multiply | 3.87 ns | — | 1.05 ns | **3.7×** | — |
| `sin_cos` | 172.7 ns | 24.1 ns | 24.3 ns | 7.1× | **0.99×** |
| `atan2` | 253.1 ns | 37.8 ns | 19.6 ns | 12.9× | 1.93× |
| `sqrt` | 165.2 ns | 3.20 ns | 3.18 ns | 51.9× | **1.00×** |
| `exp` | 126.2 ns | 21.9 ns | 6.37 ns | 19.8× | 3.44× |
| `ln` | 69.0 ns | 16.1 ns | 7.07 ns | 9.8× | 2.28× |

Also measured, not part of the budget: a Bulk `SimRng::roll` is 13.6 ns, a
Provable one 5.33 µs — the latter being one Poseidon permutation, consistent with
the 5.1 µs measured directly in `polytope-field`.

## Verdict against §9

**`Fx` multiply within 5× of `f64` multiply — met, at 3.7×.**

This is the budget that matters most: multiply is the operation a physics tick
runs constantly, and `i128` intermediates are the thing `CLAUDE.md` accepts a
3–5× cost for. It lands inside that range, and the true scalar ratio is better
than 3.7× — the `f64` loop is a multiply-add over a slice, which autovectorizes
two-wide under `x86-64-v2`, while the `i128` loop cannot vectorize at all. The
comparison flatters `f64` and `Fx` still passes.

**Transcendentals within 3× of libm — missed, on all five.** 7.1× to 51.9×.

**512 bodies at ≥1000 ticks/second — met, with room.** Measured now that
Phase E exists: `polytope-testsim` sustains **2,479 ticks/second** on the
fixed-point variant (E1) and **2,786 ticks/second** on the strict-`f64` variant
(E1b), both single-threaded, both at 512 bodies, both timed through `replay` so
the figure includes the per-tick state root rather than the solver alone. The
budget is cleared by 2.5×.

Two notes on how that number was reached. The naive all-pairs solver the spec
describes measured **411 ticks/second** — 130,816 pair tests per solver pass is
simply more arithmetic than a 1 ms tick affords in `Fx`. `collide_pairs`
therefore bins bodies into a uniform grid whose cell is wider than the widest
possible contact, so the pair *set* is identical to the naive one;
`grid_finds_every_naive_pair` checks that equivalence against a world the
simulation actually produced.

The *set* is identical, the visit order is not — the grid walks each body's nine
neighbouring cells, so for a given body the partners arrive grouped by cell
rather than by ascending index. Impulses mutate both bodies and a body can be in
several pairs, so the trajectories differ from what a naive all-pairs loop would
produce. That is not a determinism concern: the order is a pure function of
position and index, identical on every platform, which is why the acceptance
roots are stable. It does mean "swap the grid back out for the naive loop" is a
protocol change and not a refactor. And E1b being **faster than E1** is the
expected shape rather than a surprise: the inner loop is dominated by multiply,
where `Fx`'s `i128` intermediate is the 3.7× this document already accounts for.

## Why the transcendentals are slower

Structural, and the same trade the project already accepted for multiply.

libm evaluates a short polynomial on the hardware floating-point unit — a handful
of fused operations and, for `sqrt`, a single `sqrtsd` instruction of about 15
cycles. The `Fx` implementations are fixed-count integer loops with `i128` and
`u128` intermediates, chosen because that is what makes them bit-identical on
every platform:

- **`sqrt`, 51.9×** — the worst, and the least surprising. It is 48 digit-by-digit
  iterations of 128-bit arithmetic against one hardware instruction. There is no
  version of "reproducible integer square root" that competes with `sqrtsd`.
- **`exp`, 19.8×** — a degree-20 Horner in U1.127, where each step is a
  128×128→high-128 multiply built from four 64×64 products. Roughly 80 machine
  multiplies against libm's dozen.
- **`atan2`, 12.9×** and **`sin_cos`, 7.1×** — 32 CORDIC iterations on `i128`
  and `i64` respectively. `sin_cos` at 7.1× is the closest of the five, because
  `i64` shifts and adds are single instructions.
- **`ln`, 9.8×** — an 11-term Horner on `i128`.

## What it costs in practice

Nothing, at the scale M0 and M1 operate at. A 30 Hz tick is 33.3 ms. At 512
bodies:

| Work per tick | Cost | Share of a tick |
|---|---|---|
| 512 `Fx::sqrt` | 85 µs | 0.25% |
| 512 `sin` + `cos` | 88 µs | 0.27% |
| 512 bodies × 10 transcendentals each | 1.1 ms | 3.3% |

The spec also routes the hot paths away from the slowest function on purpose:
§4.6 makes squared-magnitude comparison the idiom precisely so that distance
checks never call `sqrt`, and `PROJECT.md` §2.4 wants the same thing for a
different reason — square root is expensive to arithmetize in an M8 circuit. The
design was already avoiding the 51.9× case before it was measured.

## Recommendation

**Do not revise the fixed-point approach.** §9's trigger is "if these are badly
missed, the fixed-point approach needs review before M1 builds on it". The
multiply budget — the one that governs the inner loop — is met, and the
transcendental multiples, while large, are a fraction of a percent of a tick at
M0 scale.

If a profile ever shows transcendentals hot, in increasing order of cost:

1. **Use the strict-`f64` path where the domain allows it.** `polytope-f64` is
   0.99–3.44× libm, and `sin_cos` and `sqrt` are free — `sqrt` because it *is*
   the hardware instruction, and `sin_cos` because a fixed Taylor evaluation is
   what libm does anyway. Anything in the `f64` physics domain (spec v1.0 §2)
   should be calling these rather than the `Fx` versions regardless.
2. **Seed `Fx::sqrt` from an integer estimate** to cut its 48 iterations to a
   handful of Newton steps. Correctness is pinned by the C3 table either way,
   and `sqrt` is currently exact with room to spare.
3. **Reduce CORDIC iterations.** The accuracy bound is 2 ULP and `sin`/`cos`
   measure 0, so there is headroom — but the iteration count is written into
   `SPEC.md` §4.3, so this is a spec change, not an optimisation.

Option 1 needs no change to anything and is where the `f64` domain should already
be looking.

## Regression tracking

`VERIFICATION.md` §1.8 also asks that these be tracked over time, with a
regression over 20% failing the build. That is **not implemented** — it needs
committed baselines and a nightly job, and a threshold on a machine whose clock
speed varies is worse than nothing if it flakes. Tracked as deferral D2 in
`VERIFICATION.md` §2.1.
