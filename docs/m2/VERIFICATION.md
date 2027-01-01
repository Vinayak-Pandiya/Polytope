# Polytope M2 — Verification & Exit

**Approved by the owner 2027-01-01.** Test plan, adversarial checks, then the sign-off
checklist that gates M3's physics dependency and M5/M6. Numbers marked **proposal** come
from `SPEC.md` and need D-17.

Every test with randomness uses a **fixed committed seed** (M0 practice). "Replays
identically" always means: per-tick world roots, rejection stream, `PhysicsFault` stream
and hitbox-query stream, bit for bit, on all three platforms.

---

## 1. Test plan

### 1.1 Fork and audit

| Test | Asserts |
|---|---|
| Pristine vendor | The fork's first commit equals the upstream tag tree named in `VENDOR.md` |
| Lint | Zero findings in both fork crates; deferral D3 closed |
| Features | Resolved features of the fork contain none of `std`, `parallel`, `simd*`, `simd8`, `profiler`, `serde*`, `debug-render`, `rkyv`, `bytemuck`, `enhanced-determinism` (its `libm` routing is replaced) |
| Closure | Dependency audit finds no `mul_add` or libm in the fork's normal-dependency closure; no `rayon`, `web-time` in it |
| Only edge | No crate but `polytope-physics` depends on the fork |
| `sqrt` | `polytope-f64` software `sqrt` equals hardware `sqrt` on the golden table, 10⁸ seeded inputs, ±0, subnormals, max, powers of four |
| Forbidden `f64` ops | None of SPEC §5's names in any StrictF64 file |

### 1.2 Stateless step and hidden state

| Test | Asserts |
|---|---|
| Insertion order | Bodies and colliders inserted in shuffled orders → identical 300-tick output |
| BVH order | Reversing the BVH's internal child order (test hook) → identical output |
| Resume | Save at every 97th tick, load, continue → every later root equals the uninterrupted run |
| Cache drop | Dropping the terrain-collider cache at a random tick → identical later roots |
| Hidden-state catch | A test hook that keeps one cross-tick cache unhashed is caught by the resume test |
| Finiteness | An injected NaN velocity produces a `PhysicsFault`, the body's previous pose and zero velocity, identically on three platforms; no NaN bit pattern is ever hashed |

### 1.3 Terrain collision

| Test | Asserts |
|---|---|
| Write-order independence | One section from two write orders → bit-identical collider arrays |
| Seams | Across a 4×4×4 section block spanning a chunk border: every seam triangle once, none missing |
| Render agreement | Collider vs `polytope-mesh` LOD 0 vertices within 1e-4 m over ≥ 200 surface sections |
| Liquid excluded | A water-filled cavity has no collider inside it |
| Same-tick rebuild | `Mine` under a resting body → the body falls in that tick's step |
| Independence | Static: no sim crate depends on `polytope-mesh` (M1 check, unchanged) |

### 1.4 Character controller

| Test | Asserts |
|---|---|
| Step offset | Placed ledge of 0.6 m climbs; 0.65 m does not |
| Slope limit | Constructed 49° plane climbs; 51° slides |
| Ground snap | Downhill at walk speed stays grounded every tick |
| Wall slide | A wall at 45° to the move slides; a wall at 90° stops |
| Jump | Clears a 1 m placed block from standing |
| Sinking | Capsule bottom within **5 cm** (proposal) of the rendered surface at 10⁴ grounded samples on hills, caves, overhangs |
| Tunnelling | At 55 m/s along every axis and diagonal, against a 1-voxel wall: never ends a tick overlapping solid |
| Borders | Walk in all 8 directions across a chunk border and the torus seam: no snag, no fall-through, home chunk switches that tick |
| Fly | Through a cave without touching solid |
| Swim | Enters in placed water, rises with `dir.y > 0`, exits with a jump |
| Bury | A solid placed intersecting the capsule is `WouldBury`; one touching it is accepted |
| Scaffold gone | No `sim-core/src/player/`, no `player` `POLICY_OVERRIDES` entry |

### 1.5 Hitboxes

| Test | Asserts |
|---|---|
| Reference agreement | Capsule–capsule, sphere–box, ray–capsule vs closed form on 10⁵ cases: hit/miss exact, distance within 1e-9 m |
| Ordering | Shuffled body insertion → identical result lists; exact ties ordered by `EntityId`, then index |
| Set bound | A 17th hitbox is rejected |
| Stream | Per-tick query results are in the replay trace and compared |

### 1.6 Chunk entities

| Test | Asserts |
|---|---|
| Payload canonical | One group, N random write orders → one payload hash |
| Designation independence | Same group via two different boxes → one payload |
| Decomposition exact | Boxes cover exactly the solid voxels, no overlap, for 10⁴ random groups |
| Decomposition determinism | Box list identical on three platforms |
| Reject reasons | Each of `CrossesChunk`, `NothingToPromote`, `VolumeTooLarge`, `TooComplex`, `WouldBury`, `OutOfReach` has a test, and replays |
| Promote effect | 4×4×4 cube: exactly 64 voxels removed, one body spawned, colliders rebuilt that tick |
| Dynamics | Cube falls, lands, rests; a 10-box stack rests within 3 s (proposal) |
| Migration | A body crossing a border changes entity branch that tick; inclusion path verifies in the new chunk |
| Despawn | Fall below y = −512 despawns at the same tick everywhere |
| Persistence | Save → load with 64 entities → saved root; next tick identical |

### 1.7 Addressing and formats

| Test | Asserts |
|---|---|
| Unique encoding | `encode(decode(b)) == b` for every accepted v2 input, fuzzed |
| v1 compatibility | The M1 v1 log still decodes in the M1 replay path only |
| Cross-border edit | 3 m across a border and across the torus seam accepted; non-adjacent chunk `NotAdjacent` |
| Box across border | `FillBox` and `Promote` across a border → `CrossesChunk` |
| Worldgen golden | `roots.txt` unchanged by M2 |
| Default chunk node | Untouched chunk's on-demand v2 node equals the explicit build |
| Old saves | Store layouts 1–3 refused with a message |
| Water rules | Place water, mine water, place solid into water: each replays; liquid with density < 128 is `InvalidVoxel` |

### 1.8 Soak and fuzz

Nightly physics fuzz (promotions, pushes, edits under bodies, resumes) and nightly soak
(M1 soak + 64 entities + a character across 25 chunks of one world).

---

## 2. Adversarial checks the verifier must run

In addition to the definition of done (ROADMAP §4.3), on every M2 branch that touches
physics:

1. **Perturb and expect red.** Change one operation by one ulp (gravity, a contact
   normal, the skin offset) and confirm the physics replay gate fails and names the first
   divergent tick and `EntityId`. Reverse the broadphase pair sort: the output must stay
   identical if the sort is real, and the gate must catch it if the sort was removed.
2. **Resume at an unlucky tick.** Save in the middle of a promotion tick, a chunk-border
   crossing and a stack collapse; load; compare.
3. **Shuffle everything.** Insertion order of bodies, colliders, sections and hitboxes;
   edit order within a tick where the commands commute.
4. **Hunt hidden state.** Grep the fork and `polytope-physics` for any `static`, `Cell`,
   `RefCell`, `OnceCell`, `lazy`, cache field or counter that survives a step; each must be
   in the `AUDIT.md` hidden-state table as rebuilt or removed.
5. **Hunt float traps.** `min`, `max`, `clamp`, `powi`, `mul_add`, `abs_sub`, `%` on
   floats, `as f32`, float literals with `f32` suffix, `sort_by` with `partial_cmp`.
6. **Bypass the client.** Send out-of-reach, cross-chunk, non-adjacent, over-volume and
   malformed v2 commands directly into the input log; each must be a deterministic
   rejection, not a client-side filter.
7. **NaN injection.** Force a NaN into a body through a test hook on x86-64 and aarch64;
   the hashed result must be identical.
8. **Stand where the player sees.** Walk the client in a real window on the C5 terrain
   and on placed-block stairs; the feet must not visibly sink or float (game-grade:
   ≤ 5 cm, proposal).
9. **Invariant 12.** Check that no code path builds a collider, a query or a contact
   from anything `f32` or from `polytope-mesh`, including tests that later become
   helpers.

---

## 3. Exit criteria

M2 is complete when **every** line is true.

### Determinism

- [ ] **Physics replay gate** green and blocking, green for ≥ 10 consecutive merges.
- [ ] Resume test inside the gate green.
- [ ] Each of the gate's seen failures: one-ulp perturbation and removed pair sort, with
      a diagnostic naming the first divergent tick and `EntityId`.
- [ ] M0 and M1 gates still green; `roots.txt` unchanged; `save.txt` and `edit_replay`
      goldens regenerated once by ROADMAP §4.6 on Windows.
- [ ] Zero lint findings in the fork; D3 closed; no new `DEFERRALS` entry.

### Architecture

- [ ] The step is stateless (SPEC §7.1) or D-7 was formally amended.
- [ ] Only `polytope-physics` depends on the fork; fork features within the allowed set.
- [ ] No sim crate depends on `polytope-mesh`; terrain collision built in the sim in
      strict `f64`.
- [ ] Input log v2 with `WorldVoxel`; no `f32` anywhere in `InputCommand`.
- [ ] M1 scaffold deleted, with its policy override.
- [ ] Chunk-entity colliders are a pure function of the canonical payload.

### Function

- [ ] A player walks, flies and swims the C5 terrain across chunk borders and the torus
      seam, with the §1.4 results.
- [ ] A player promotes a voxel group, it falls, stacks and persists through save/load.
- [ ] Hitbox queries pass §1.5.

### Operational

- [ ] Every `SPEC.md` §18 budget met or analysed.
- [ ] Nightly physics fuzz and soak green for **two weeks**.
- [ ] `VENDOR.md` records upstream tag, SHA and every local patch.
- [ ] Named deferrals recorded with owners and due milestones.

### Explicitly not required

Joints, ragdolls, vehicles, fluid flow, creatures, combat, networking, riding bodies,
demotion, VHACD. If any exist at exit, review them for removal.

---

## 4. Sign-off

| Role | Confirms |
|---|---|
| **Engine lead** | Exit criteria met; no hidden cross-tick state; the fork is audited, not rewritten |
| **Infrastructure / CI owner** | Physics replay gate blocks, is required on `master`, retains artifacts, alerts |
| **A developer who did not write M2** | From a clean checkout, following only the README: walked, swam, flew, promoted and stacked an entity, saved on one platform and loaded on another with matching roots |
| **Presentation lead** | Feet on the rendered surface, water and entity rendering acceptable as a base for M3 |

## 5. If M2 slips

**The audit overruns (R15).** Narrow the surface, do not widen the tolerance: drop
unused Rapier modules (joints, multibody, CCD if unused, FEM) from the fork rather than
audit them. If still over, escalate to the owner with `AUDIT.md`; do not rewrite the
solver.

**Stacking is poor without warm-starting.** Raise solver iterations first (measured);
only then invoke the D-7 fallback (hashed solver branch).

**Cross-platform divergence.** Almost certainly a `min`/`max` zero sign, a NaN, a
reachable SIMD path or an unsorted order. Find the operation; never add a tolerance,
never regenerate a golden to go green.

**Controller feel disappoints.** Tune constants (D-10) in the controller, not in the
collider. Constants are state: changing one regenerates the physics golden by §4.6.
