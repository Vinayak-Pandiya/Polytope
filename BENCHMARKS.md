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

---

# M1 budgets

`SPEC.md` §15 lists eight. One command measures every part that needs no GPU:

```bash
cargo run --locked --release -p polytope-benches --bin budgets
```

It prints a table and never fails on a miss. `.github/workflows/budgets.yml` runs it on
the three CI platforms; the table is in each job's summary, in its annotation, and in the
`budgets-<os>` artifact. "Met" is judged on the median and says so when the p90 is over.
"Part only" means the number is a lower bound: over the limit it is a miss, under it it
proves nothing.

The timing asserts in `crates/polytope-benches/tests` are regression tripwires, not this
table.

## Machines

Numbers below are from GitHub's hosted runners: shared, virtual, and without a GPU. They
are neither the reference machine nor the medium tier. Release profile, one run per
platform. Linux and Windows: commit `e236056`, Budgets run 52183265694. macOS: commit
`6aee504`, Budgets run 52181723408; the later macOS jobs got no machine. The code measured
is the same in both; only the report changed, gaining the "terrain meshed" row and the
split of the dense rehash, so macOS has neither.

| | Linux | Windows | macOS |
|---|---|---|---|
| Runner | `ubuntu-24.04` | `windows-2025` | `macos-15` |
| CPU | AMD EPYC 7763, 4 threads | AMD EPYC 7763, 4 threads | Apple M1 (virtual), 3 threads |
| RAM | 16 GB | 16 GB | 7 GB |

## Results

Median / p90.

| Budget | Limit | Linux | Windows | macOS | Verdict |
|---|---|---|---|---|---|
| Generate one surface section, cold column | < 2 ms | 0.832 / 1.053 ms | 0.890 / 1.117 ms | 0.716 / 1.192 ms | met |
| Mesh one section, LOD 0 | < 1 ms | 0.285 / 0.453 ms | 0.361 / 0.577 ms | 0.235 / 0.401 ms | met |
| Edit to visible: decode and remesh, CPU part | one frame, 16.7 ms | 0.556 / 0.651 ms | 0.699 / 0.863 ms | 0.471 / 0.709 ms | part only |
| Sim tick, walking + 1 edit | < 5 ms | 0.017 / 0.018 ms | 0.018 / 0.019 ms | 0.028 / 0.044 ms | met |
| Rehash after a one-voxel edit, generated section | < 0.2 ms | 0.016 / 0.092 ms | 0.017 / 0.095 ms | 0.027 / 0.126 ms | met |
| Rehash after a one-voxel edit, dense section | < 0.2 ms | 0.517 / 0.538 ms | 0.498 / 0.529 ms | 0.543 / 0.966 ms | **not met** |
| Memory, default view (radius 8), no renderer | < 1.5 GB | 205 MiB | 202 MiB | 220 MiB | part only |
| Memory, whole chunk at LOD 0, no renderer | < 1.5 GB | 682 MiB | 689 MiB | 757 MiB | part only |
| Cold start to terrain meshed, no window | < 10 s | 2.56 / 2.56 s | 2.76 / 2.76 s | not measured yet | part only |
| Cold start to walkable, no window | < 10 s | 3.93 / 3.93 s | 3.94 / 3.94 s | 3.95 / 3.95 s | part only |

## Analysis

**Rehash, dense section: missed on all three, at 2.5 to 2.7 times the limit.** A section is dense when it holds
more than 4,096 distinct (material, density) pairs. A smaller section patches its
canonical bytes in place after an edit; a dense one is re-encoded in full. That encoding
is the cost: 0.46 ms on Linux and 0.44 ms on Windows, against 0.03 ms to hash the
98,306 bytes. None of the 398 non-uniform sections in the sample is dense, and the miss
is a tenth of the 5 ms tick, so this is a worst case to know about, not something to fix
for M1. The fix, if a real world produces dense sections, is to patch the three bytes of
the changed voxel and keep a count per distinct value, so that the encoder still notices
when the section fits a palette again.

**Memory: not missed, but the CPU rows understate the client.** The report holds indexed
meshes. The client splits each mesh by material without sharing vertices
(`split_by_material`) and keeps its copy after upload (`RenderAssetUsages::default()`).
By arithmetic, not measurement: the whole chunk is 9,506,168 triangles, times 3 vertices,
times 28 bytes (position, normal, index), which is 762 MiB in RAM and the same again on
the GPU. Measure this one first on a real machine at `--radius 32`.

**Cold start: walkable time is the fall, not the load.** The player drops 150 m from the
default spawn and lands on a fixed tick, so all three platforms give 3.93 to 3.95 s. Terrain is meshed
before that. A slower machine shows up in the "terrain meshed" row first.

**Sim tick: the tail is generation.** The slowest ticks, 1.0 to 1.1 ms on
Linux and Windows and 2.8 ms on macOS, are consistent
with the first edit in a section having to generate it.

**LOD regions: no §15 row, but the cost blocks the 1 km view (H-LOD).** From E5's tester,
in Docker on a developer PC with other builds running, two runs of `lod_timing`:

| | Run 1 | Run 2 |
|---|---|---|
| Mesh one level 3 region, median | 159 ms | 204 ms |
| Level 4 | 546 ms | 758 ms |
| Level 5 | 2,726 ms | 2,078 ms |

Meshing a full 1 km view takes 16 to 23 s on one thread. E5 recovered only 10–25% of the
LOD build cost. A frame at 60 fps is 16.7 ms, so regions have to be built off the frame
and reused; the options are in H-LOD, `docs/roadmap/m1-remaining.md`.

## What each row covers

- **Generate**: every non-uniform section of a 64-column sample, each from a new
  generator, so the section pays for its column's heightfield. With a warm column it is
  cheaper.
- **Mesh**: `RenderWorld::mesh`, the call the client makes, on every loaded section that
  has a surface, neighbours included.
- **Edit to visible, CPU part**: 150 single-voxel edits sent through the bridge; the time
  to decode the changed section and rebuild every mesh the tick names. §15 gives no
  milliseconds, so the limit shown is one 60 fps frame.
- **Sim tick**: 600 ticks of the bridge's schedule on the real world. The player walks
  and jumps, and every tick applies one edit near them. An edit that is the first in its
  section also generates that section, which is the slow tail.
- **Rehash**: one voxel write, canonical encoding, leaf hash and path to the branch root,
  on a generated section and on a synthetic one with 5,000 distinct voxels.
- **Memory**: resident memory of a process holding the sim, the decoded copies and the
  LOD 0 meshes. No Bevy, no GPU buffers, no LOD regions.
- **Cold start**: from `Bridge::start` to the 3 × 3 columns around the spawn decoded and
  meshed, and to the player standing there after the drop from the default spawn. It
  has no window, renderer or shader compilation, and the runs share one process, so only
  the first can meet a cold disk cache.

## Not measured, and how to measure it

These need a person at a real machine. Hosted runners have no GPU, and nothing here is
estimated from the rows above. No medium-tier machine has been named yet: record its
CPU, GPU, RAM and disk with the numbers.

| Budget | What blocks it |
|---|---|
| Edit to visible remesh, first frame after the tick | **Not landed yet: E4.** |
| Cold start from a save | Not measured yet: the `budgets` binary starts new worlds only |
| Memory with the LOD view | The client does not draw LOD regions (H-LOD) |
| 60 fps at 1 km view distance | GPU; and one chunk is 1,024 m, so a 1 km view exists only from its edge, at LOD 0 |
| Cold start with a window | GPU |

**Frame rate.** Start at the chunk's edge, looking across it:

```bash
cargo run --locked --release -p polytope-client -- --radius 32 --spawn 512,150,1000 --cam 512,140,1000,0,-10
```

Wait until the section count in the overlay (F3) stops rising, then read its fps.
The client presents with vsync, so the reading cannot pass the display's refresh rate:
60 on a 60 Hz display means "at least 60".

**Memory.** With that client loaded, in PowerShell:

```powershell
(Get-Process polytope-client).PeakWorkingSet64 / 1GB
nvidia-smi --query-compute-apps=name,used_memory --format=csv
```

On Linux, `grep VmHWM /proc/$(pidof polytope-client)/status`.

**Cold start.** After a reboot, with the client already built:

```powershell
Measure-Command { .\target\release\polytope-client.exe --screenshot cold.png }
```

It exits about 60 frames after everything in view is loaded, so the time is an upper
bound on walkable. A pass under 10 s is a pass; over it, time by hand until the player
can move.
