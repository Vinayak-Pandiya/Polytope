# CLAUDE.md additions for M2 — approved 2027-01-01

To be merged into `.claude/CLAUDE.md` when the owner approves the M2 kit. Everything in
the M0 and M1 `CLAUDE.md` still applies. Read `docs/m2/SPEC.md`, `PLAN.md`,
`VERIFICATION.md`, `DECISIONS.md`.

## What this milestone is

Physics as consensus state: a vendored, audited Rapier fork; terrain collision extracted
in the sim from the density field; a capsule character controller; hitbox queries;
chunk entities. The simplification is in the *model* (capsules, boxes, game-grade
tolerances), never in determinism.

## Commands (added)

```bash
cargo run --release --locked -p polytope-worldtool -- physics-replay --log crates/polytope-worldtool/golden/physics_replay.log --out <dir>/physics.trace
cargo run --release --locked -p polytope-worldtool -- physics-replay --verify --dir <parent> --expect-platforms 2 --golden
cargo test -p polytope-physics --release --locked resume      # save/load/continue at every 97th tick
```

## Crate classes (added)

| Class | Crates |
|---|---|
| **Sim** (StrictF64 policy, whole crate) | `polytope-physics`, `polytope-rapier3d` (`vendor/rapier3d-f64`), `polytope-parry3d` (`vendor/parry3d-f64`) |

The fork is sim code. Treat every line of it as if you wrote it.

## Invariants added by M2

17. **The physics step is a pure function of hashed state and tick input.** No Rapier
    structure survives a step. Anything that must persist across ticks is in the hashed
    `Body` state. (SPEC §7.1.)
18. **Rapier handles are not identity.** Never hash, persist, sort on, compare across
    ticks, or expose a handle outside `polytope-physics`. Identity is `EntityId`.
19. **No non-finite value reaches hashed state.** NaN bit patterns differ between x86-64
    and aarch64. Check, then hash.
20. **The fork stays audited.** No `#[allow]`, no lint exemption, no forbidden feature
    (`std`, `parallel`, `simd*`, `profiler`, `serde*`, `debug-render`). Only
    `polytope-physics` depends on it. Upstream changes are single reviewed cherry-picks
    logged in `vendor/VENDOR.md`, each a determinism event.
21. **Terrain colliders are extracted in the sim, in strict `f64`, from the density
    field**, by the Surface Nets rule. Never from `polytope-mesh`, never from a LOD,
    never from `f32`. (Refines invariant 12.)
22. **Collision is material-phase-aware.** Only `Solid` voxels collide. Phase comes from
    the material table, never from a density threshold alone or a boolean.
23. **Every coordinate in the input log and in state names its chunk**: `WorldVoxel`,
    `WorldPos`. Chunk-local parts keep M1's frame.
24. **A chunk entity's collider, mass and mesh are pure functions of its canonical
    payload.** Only the payload (and its hash) is state.
25. **Query results have a total order**: `(toi or distance by total_cmp, EntityId,
    index)`. Never return "whatever the BVH found first".

## Specific traps

- **`f64::min` / `max` / `clamp`.** Rust leaves the sign of a zero result unspecified
  when inputs compare equal. Use `polytope_f64::{min, max, clamp}`.
- **`powi`, `hypot`, `sin_cos`, `to_degrees`.** Not in the permitted set. Rapier and
  parry use them; the audit replaces every one.
- **`enhanced-determinism` is not our determinism.** Upstream's feature routes to the
  `libm` crate. It is still libm. Use `polytope-f64`.
- **glam SIMD.** `glamx` must build with `scalar-math`. A SIMD dot product sums in a
  different order than the scalar one.
- **`sort_by(partial_cmp)`.** Panics on NaN and is ambiguous on ties. Sort by
  `total_cmp`, then by id.
- **Warm-starting.** Rapier's solver warm-starts from last step's impulses. The stateless
  step drops them on purpose. Do not "fix" stacking by keeping a cache across steps; raise
  iterations or escalate D-7.
- **Section-seam bumps.** A capsule sliding over two trimesh colliders can catch on the
  shared edge. Seam quads are owned by one section (SPEC §8.2) and `FIX_INTERNAL_EDGES`
  is on. If a capsule hops at a seam, that is the bug.
- **Chunk rebasing rounds.** Re-expressing a position in a neighbour's frame is one
  rounding. It is deterministic; do not round-trip positions between frames to "check".
- **Step offset on smooth terrain.** The isosurface turns a 1 m placed block into a
  chamfered ledge. Test steps with placed blocks and constructed planes, not worldgen
  hills.
- **Skin offset.** The controller keeps the capsule 1 cm off the surface. Measure sinking
  against the render surface, not against zero.
- **Swim is a state, not a command.** It follows `phase_at(capsule centre)`. Never add a
  "swim toggle" to the input log.
- **Water is not empty.** `Place` into water is allowed; `Mine` on water clears it.
  Collision ignores it. The mesher skips it. Each rule lives in exactly one place.
- **Scaffold.** `sim-core/src/player/` is deleted in the merge that lands the controller.
  Do not port its code into `polytope-physics`.
- **Goldens.** A controller constant, a solver iteration count or a material-table entry
  is state. Changing one regenerates the physics golden by ROADMAP §4.6 on Windows,
  with the reason in the commit.

## Out of scope (M2)

Joints, ragdolls, vehicles, cloth, fluid flow, creatures, combat, networking, riding
moving bodies, demoting entities to voxels, VHACD. If you are building one, stop and ask.
