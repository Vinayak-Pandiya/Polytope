# M2 — Decisions needed from the owner

**Answered by the owner 2027-01-01.** Every recommendation below is **accepted** as
written, except D-2, which is accepted for M2 with an added end-game requirement (see
D-2, "Owner decision"). "Regenerates" names goldens rebuilt by ROADMAP §4.6.

| # | Question | Decision (2027-01-01) | Blocks |
|---|---|---|---|
| D-1 | Q8: world-level addressing across chunks | Chunk id + chunk-local coordinate, input log v2 | C1 |
| D-2 | Q11: fluids | Accepted for M2: static water. **Flowing water is required before launch** (FLUID-FLOW) | C5, D1, E2 |
| D-3 | Where the fork lives | Vendored workspace crates under `vendor/` | A2 |
| D-4 | Rapier version | `rapier3d-f64 0.36.1`, `parry3d-f64 0.31.1`, pinned to tag SHA | A2 |
| D-5 | Fork parry too? | Yes. Not nalgebra/glam/simba unless the audit forces a patch | A2, B6 |
| D-6 | M1 scaffold deletion timing | In the same merge that lands the controller | E4 |
| D-7 | Hidden solver state | Stateless step; fallback hashed solver branch | B7 |
| D-8 | Terrain collision representation | Sim-side f64 Surface Nets trimesh per section | D1 |
| D-9 | Convex decomposition | Integer greedy axis-aligned boxes, ≤ 64 | G2 |
| D-10 | Controller constants | SPEC §10.2 table | E1 |
| D-11 | `polytope-f64` no_std and forbidden f64 ops | Software sqrt; ban `min`/`max`/`clamp`/`powi`… | A1, A3 |
| D-12 | Hash and store formats | `0x15` chunk node for physics worlds only; store layout 4 | C2, C3 |
| D-13 | Promotion designation | Box, all solid voxels in it, ≤ 16³ and 4096 voxels | G3 |
| D-14 | Sleeping | No sleeping in M2 | B5 |
| D-15 | Golden platform | Regenerate on Windows, as ROADMAP §4.6 says | C4, H1 |
| D-16 | Named deferrals | PLAN.md list | kit approval |
| D-17 | Budgets | SPEC §18 proposals | H3 |
| D-18 | Hitbox broadphase | None in M2; brute force sorted | F2 |
| D-19 | Lint deferral while the fork is dirty | Named deferral D3, prints count, fork unusable until closed | A3 |

---

## D-1 — Q8: addressing across chunks

**Question.** M1 edits address one chunk (`VoxelCoord` is chunk-local; ROADMAP Q8). M2's
player crosses chunk borders, and M7's chunk authorities sequence per chunk. How does an
edit or a body name a place?

**Recommendation.** `WorldVoxel { chunk: ChunkId (u64), local: VoxelCoord }` and
`WorldPos { chunk, local: [f64; 3] }` everywhere in the input log and state; input log v2
(`INPUT_VERSION = 2`, SPEC §15). Chunk-local parts keep M1's frame and bounds. Reach is
checked after translating the target into the actor's chunk by the adjacency offset; a
non-adjacent target is `NotAdjacent`. A `FillBox` or `Promote` must lie in one chunk
(`CrossesChunk`). A body's home chunk is the chunk holding its position at tick end.

**Why.** It is the spec's own model: chunks have stable IDs and mutable coordinates
(spec §3), and object authority is "the chunk containing the thing being affected" (spec
§8.2). A global integer coordinate would break under hot insertion (coordinates shift)
and under the torus wrap (two coordinates, one voxel). Rejecting cross-chunk boxes keeps
every edit inside one authority's sequence at M7; a box across a border is two commands.

**Consequences.**
- Regenerates: `edit_replay.log` (re-recorded as v2, chunk 0), `edit_replay.txt`,
  `save.txt`. `roots.txt` does not change (D-12).
- The v1 decoder stays for the M1 log only; saves of store layout ≤ 3 are refused (D-12).
- H2 soak stops being "25 separate worlds": it walks 25 chunks of one world (closes the
  M1 H2 deviation).
- M1 Q18 ("a world is one chunk, so a save is too") is superseded: a save holds every
  chunk with state.
- Wire cost: 20 bytes per coordinate instead of 12.

**Alternative.** Global `i64` voxel coordinates with the layout resolving the chunk:
smaller log, but wrong under hot insertion and the torus, and M7 would redo it.

## D-2 — Q11: fluids, minimal model

**Question.** PROJECT §3.11 needs a water material and queryable water presence for
swimmers. Spec v1.0 has no fluid model. What is the least that serves M2 swimming and M3
aquatic creatures?

**Recommendation.** SPEC §9: a compiled-in, versioned material table in `polytope-voxel`
(`phase ∈ {Empty, Solid, Liquid}`, `mass_density`); water = `MaterialId(6)`, always full
(density ≥ 128); presence per voxel from the phase; static, no flow; `Place` water into
empty, `Place` solid replaces liquid, `Mine` clears liquid; collision ignores liquid;
worldgen unchanged.

**Why.** It is a table, not a boolean, as §3.11 requires; it adds no per-voxel storage
(phase is a flyweight per material, spec §12); swimming needs only "is this voxel
water"; M1 roots do not move.

**Consequences.** No oceans until a later sea-level `StackId` (separate decision, moves no
existing golden). No currents, pressure, or spreading; a mined dam does not drain. Three
M1 edit rules change (input contract, in v2). The mesher and client gain a water surface.
A later flow model must keep "phase per material, presence per voxel" or migrate saves.

**Alternative.** A per-region water level field: oceans for free, but new hashed state
and a second source of truth for presence. Not needed for M2.

**Owner decision (2027-01-01).** Accepted for M2: water is static, with no flow. **Flowing
water is a requirement of the finished game.** It is tracked as work package FLUID-FLOW in
`docs/roadmap/later-milestones.md`. Constraints on M2 so flow can be added without a
migration:
- For a `Liquid` material, the voxel's density byte is its **fill level** (0–255). M2 only
  writes full water (255) and treats any liquid voxel ≥ 128 as water for presence; a later
  flow model changes the level, not the encoding.
- Presence stays "phase per material, level per voxel"; no second source of truth.
- Flow, when it comes, is sim: a deterministic integer update (fixed order, fixed budget
  per tick, hashed like any edit), never a float fluid solver.

## D-3 — Fork location

**Recommendation.** Vendored workspace members: `vendor/rapier3d-f64` and
`vendor/parry3d-f64`, packages `polytope-rapier3d` and `polytope-parry3d`, with
`vendor/VENDOR.md`. First commit is the upstream tree byte for byte.

**Why.** The audit diff must be visible to the verifier in `git diff` (a submodule hides
it in another repo); the lint scans workspace members with no new code; per-agent
worktrees and CI need no submodule steps.

**Consequences.** Tens of thousands of lines of upstream source in the repo; clone size grows.
Upstream tracking is cherry-pick only. Licence: Apache-2.0 notices kept in `vendor/`.

## D-4 — Rapier version

**Recommendation.** `rapier3d-f64 0.36.1` and `parry3d-f64 0.31.1`, the newest on
crates.io on 2027-01-01; pin the git tag's commit SHA. `rust-version` 1.86 ≤ our 1.95.0.
No re-vendoring during M2.

**Consequences.** Later upstream fixes cost a cherry-pick plus a full gate run each. Parry
0.31 uses `glamx` (glam) and Rapier 0.36 still uses nalgebra: both enter the audit.

## D-5 — Is parry forked too?

**Recommendation.** Yes, parry is forked with Rapier: it holds the shapes, queries, BVH,
contact generation and the character controller's casts, so most audit edits land there.
nalgebra, glamx/glam, simba and num-traits are **not** forked; if B6 finds a reachable
`mul_add`, libm call, SIMD path or unordered iteration, the minimal fix goes into a
`[patch.crates-io]` vendored copy logged in `VENDOR.md`.

**Consequences.** Two forks to own. Patches to math crates stay small and reviewed
instead of a blanket fork of four crates.

## D-6 — M1 scaffold deletion timing

**Recommendation.** Delete `crates/polytope-sim-core/src/player/` and its
`POLICY_OVERRIDES` entry in the same merge that lands the capsule controller (PLAN E4),
after E1–E3 pass on their branch. No coexistence on `master`, no feature flag.

**Why.** Two controllers means two player encodings, two `Actor` impls and a flag that
the gates must cover in both positions. The scaffold is "replaced wholesale at M2"
(PROJECT §4).

**Consequences.** The client walks on the scaffold until E4; E4's merge regenerates the
edit-replay golden (player state encoding changes). H-SINK and H-SCAFFOLD close by
deletion.

## D-7 — Hidden solver state

**Question.** Rapier keeps warm-start impulses, contact graphs, incremental BVHs and
handle free-lists across steps. None is hashed. Spec §8.7's single-tick re-run and every
resume from a save need the tick to be a function of committed state.

**Recommendation.** The **stateless step** (SPEC §7.1): rebuild Rapier's sets from hashed
state in sorted order every tick, step once, drop them. Measure stacking in B7.
**Fallback**, only if a 10-box stack does not rest within 3 s: keep a persistent pipeline
and add a hashed solver branch (pairs sorted by key, with impulses) under tag `0x16`.

**Consequences.** Correct resume and bisection by construction; no handle-order bugs.
Costs: no warm-start (more solver iterations, measured), rebuild cost per tick (SPEC §18
budgets include it). The fallback adds a large, frequently changing hashed branch and
a save-format change.

## D-8 — Terrain collision representation

**Recommendation.** A per-section `TriMesh` extracted **in the sim**, strict `f64`, by the
Surface Nets rule at density 128 (SPEC §8.2). An independent implementation in
`polytope-physics`, sharing only the rule with `polytope-mesh`; a test (PLAN D4) keeps
them within 1e-4 m.

**Why.** It is the only option where the capsule rests on the surface the player sees
(the H-SINK fix) while respecting invariant 12 (sim, `f64`, from the field). Parry's
capsule-vs-trimesh path is the best-exercised one in the engine the character
controller uses.

**Consequences.** Two Surface Nets implementations to keep in step (the D4 test is the
contract). Rebuild cost per edited section per tick (budgeted). Rejected: heightfield
(no caves), parry `Voxels` (binary cubes, the sinking bug), custom SDF shape (a rewrite).

## D-9 — Deterministic convex decomposition

**Recommendation.** Integer greedy merge of solid voxels into axis-aligned boxes in fixed
scan order, ≤ 64 boxes, else `TooComplex` (SPEC §12.3). The collider is derived from the
canonical payload, not stored.

**Why.** Exact and deterministic by construction, microseconds, nothing to audit. Spec §4
asks for "a precomputed convex-decomposition collider": a compound of boxes is one.

**Consequences.** Chunk-entity collision is boxy while its render mesh is smooth
(game-grade). Irregular groups hit the 64-box cap; the player sees a rejection. VHACD
stays a named deferral to review at M5.

## D-10 — Character controller constants

**Recommendation.** SPEC §10.2: capsule 0.3 m × 1.8 m (M1 body), eye 1.6 m, skin 0.01 m,
step offset 0.6 m, slope limit 50°, snap 0.3 m, walk 5 / fly 20 / swim 3 m/s, gravity
28 m/s², jump 9 m/s (clears a 1 m block), 4 slide iterations; sinking tolerance 5 cm.

**Consequences.** M1's "walk up a 1 m ledge without jumping" goes: 1 m placed blocks now
need a jump. That matches the capsule-controller pattern of shipped games. Every constant
is state; changing one later regenerates the physics golden.

**Alternative.** Step offset 1.0 m to keep M1 feel: looks like climbing a wall on smooth
terrain and lets the capsule mount small entities unexpectedly.

## D-11 — `polytope-f64` no_std and the forbidden-op list

**Recommendation.** Make `polytope-f64` `no_std` with a software correctly-rounded `sqrt`
(bit-equal to hardware, tested); add `min`/`max`/`clamp` with a defined zero sign and
rounding helpers; forbid in StrictF64 code `f64::min`, `max`, `clamp`, `minimum`,
`maximum`, `powi`, `powf`, `hypot`, `cbrt`, `exp_m1`, `ln_1p`, `sin_cos`,
`to_radians`, `to_degrees`, `rem_euclid`, float `%`.

**Why.** The fork must be `no_std` + alloc like every sim crate (PROJECT §2), and today
only `std` gives `sqrt`. Rust does not specify the sign of `min(-0.0, +0.0)`.

**Consequences.** A software `sqrt` is slower than the instruction (estimate 10–30×);
physics calls it often. Measured in H3. If it dominates, the alternative is a
`polytope-physics` built with `std` for `f64::sqrt` only, which needs an owner exception
to PROJECT §2.

## D-12 — Hash and store formats

**Recommendation.** Physics worlds use a new chunk node `H(0x15 || chunk_id_le u64 ||
entity || voxel || deposit)`, fixed at construction; terrain-only worlds keep `0x14`. The
world subtree covers every layout chunk, untouched ones by on-demand default. Store
layout 4; layouts 1–3 refused (as Q15 did).

**Consequences.** `roots.txt` (worldgen gate) unchanged; `save.txt` and the edit-replay
golden regenerate; every local save stops loading (M2 has not shipped; same policy as
Q15). Tags `0x16`–`0x1F` reserved for M2.

## D-13 — Promotion designation

**Recommendation.** `Promote { actor, min, max }`: every `Solid` voxel in an inclusive box
≤ 16³, at most 4096 voxels, one chunk, within reach, collider ≤ 64 boxes, not overlapping
a character. The payload is the group's tight AABB, so the designation box does not
change the result.

**Consequences.** Disconnected voxels in one box become one body (a floating
compound). Players cannot promote "just this connected piece" without a tight box. A
connectivity rule (flood fill from a seed voxel) is a possible later input version.

## D-14 — Sleeping

**Recommendation.** No sleeping in M2: Rapier's island sleeping removed (B5). Reconsider
at H3 if 512 resting entities miss budget; then sleep becomes hashed per-body state in
`Body` version 2.

**Consequences.** Resting bodies cost a full step each tick. Simple and deterministic.

## D-15 — Golden platform

**Recommendation.** Every M2 golden (physics replay, and the regenerated `save.txt` and
edit-replay) is made on the x86-64 Windows reference platform, as ROADMAP §4.6 step 1
says. This also settles the M1 F6 question ("golden made on Linux").

**Consequences.** The regeneration needs a Windows machine with the pinned toolchain.

## D-16 — Named deferrals

**Recommendation.** Accept PLAN.md's list: riding moving bodies (M6), demotion to voxels
(M5), fluid flow (M9 or title), VHACD (review M5), hitbox broadphase (M6), solver branch
(only if D-7 falls back).

## D-17 — Budgets

**Recommendation.** Accept SPEC §18 as proposals to be measured at H3, with the M1 rule:
a bad miss triggers review, not heroics.

## D-18 — Hitbox broadphase

**Recommendation.** None in M2: brute force over bodies in ascending `EntityId` with an
AABB reject. Revisit at M6 if combat-scale queries miss budget.

## D-19 — Lint while the fork is being audited

**Question.** The vendored fork starts with hundreds of lint findings; `master` must stay
green.

**Recommendation.** A named deferral `D3` in `xtask/src/lint.rs`: fork findings print
with a count and do not fail, **and** no crate may depend on the fork while D3 is open
(enforced). D3 closes at PLAN B7 with zero findings.

**Consequences.** `master` stays green and the burn-down is visible on every run. The
fork cannot influence any sim output until it is clean. Alternative: keep the fork on a
long-lived branch until B7 — avoids the deferral but loses CI on `master` for months and
invites a big-bang merge.
