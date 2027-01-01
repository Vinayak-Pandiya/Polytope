# Polytope M2 — Plan

**Approved by the owner 2027-01-01** (decisions in `DECISIONS.md`). Ordered tasks. Each has one acceptance line; do not
start a task whose dependencies are not merged, and do not merge a task whose acceptance
is unmet or whose independent verification (ROADMAP §4.4) is missing. Spec §18 estimate:
**8–12 months**.

**Owner** column: **O** = senior (Opus 5.6 class) designs and implements; **S** = junior
(Sonnet 5.6 class) implements from this plan; every task is verified by an Opus-class
verifier who did not write it (ROADMAP §4.9). Crate classes as in `xtask/src/lint.rs`
`CRATE_CLASSES`; new crates join it in the same commit.

Nothing merges to `master` before M1 signs off (ROADMAP §1). Until then M2 work lives on
branches. Phase A and the A4 spike may start at M1 sign-off, or earlier as a branch-only
spike (R15 proposal).

---

## Parallelism at a glance

```
A1 ─┬─ A2 ── A3 ── A4 ── B1‥B6 (parallel by file) ── B7 ─┬─ D1 ── D2 ── D3 ── D4 ─┬─ E1 ── E2 ── E3 ── E4 ── E5
    │                                                     ├─ F1 ── F2 ── F3        └─ G1 ── G2 ── G3 ── G4 ── G5 ── G6
C1 ── C2 ── C3 ── C4           C5 (after C1)              │
(C phase runs parallel with A4–B; needs no fork)          └─────────────── H1 ── H2 ── H3, H4, H5, H6
```

- Phase C is independent of the fork and starts with A1. D1 also needs C1 and C5; G3
  also needs C1 and C2; G6 needs C3; H1 needs C4.
- Phase F (hitboxes) needs only B7 and runs parallel with D, E, G.
- B1–B6 split by file ownership inside the fork; they can run as 3–4 parallel branches.

---

## Phase A — Groundwork

**A1. `polytope-f64` to `no_std`** · O · `polytope-f64` (sim)
Software correctly-rounded `sqrt` (SPEC §6.5); `min`, `max`, `clamp` with a defined zero
sign; `floor`, `ceil`, `trunc`, `round_half_even`. `#![no_std]`.
→ *Accept:* `sqrt` equals hardware `sqrt` bit for bit on the golden table, on 10⁸ seeded
inputs and on every edge class, on all three platforms; the crate builds with `#![no_std]`;
M0 gates unchanged.

**A2. Vendor the fork** · O · `vendor/rapier3d-f64`, `vendor/parry3d-f64` (sim), root `Cargo.toml`
Upstream tag source byte for byte (commit 1); rename packages, set features (commit 2,
SPEC §6.2); `vendor/VENDOR.md` with repo, tag, SHA, date. Both in `CRATE_CLASSES` as Sim,
both roots in `POLICY_OVERRIDES` as StrictF64.
→ *Accept:* commit 1's tree equals the upstream tag (checked by script); the fork builds
`--no-default-features --features dim3,f64,alloc` on three platforms; nothing outside
the fork depends on it.

**A3. Lint extensions** · S · `xtask` (tooling)
(a) SPEC §5 forbidden `f64` method names in StrictF64 code; (b) resolved-feature check:
the fork's enabled features ⊆ the allowed set, no `std`/`parallel`/`simd*`/`profiler`/
`serde*`/`debug-render`; (c) only `polytope-physics` may depend on the fork; (d) a named
audit deferral `D3` (**proposal**): fork findings are printed with a count and do not
fail, **and** (c) is enforced, until D3 closes at B7.
→ *Accept:* positive and negative fixtures per rule; D3 prints on every run with its
finding count; a fixture crate depending on the fork fails the lint.

**A4. Audit inventory (R15 sizing)** · O · `docs/m2/AUDIT.md`
Run the lint and the dependency audit over the fork; classify every finding by rule
(SPEC §7 A1–A13) and file; list hidden state for the stateless step; estimate.
→ *Accept:* `AUDIT.md` lists every finding with rule, file:line and planned fix; total
estimate given; if it exceeds 16 person-weeks the owner is asked before B starts.

## Phase B — Determinism audit (the fork)

B1–B6 each own disjoint files listed in `AUDIT.md`. All O for design; mechanical
replacements inside a design may be S, verified by O.

**B1. Containers and ordering** · O/S · fork
A2, A8 of SPEC §7: hash containers replaced or proven; every result-affecting order a
sort by stable key with `total_cmp` + id tie-break.
→ *Accept:* zero A2/A8 findings; a test shuffling body and collider insertion order gives
bit-identical step output over 300 ticks.

**B2. Transcendentals and float ops** · S · fork
A3, A4: every listed call through `polytope-f64`.
→ *Accept:* zero A3/A4 findings in the fork; `grep` for the §5 names in fork sources
finds none outside comments.

**B3. Broadphase and narrow-phase order** · O · fork
A9: pairs emitted sorted before the narrow phase; contact manifolds ordered by pair key.
→ *Accept:* reversing the BVH's internal child order (test hook) leaves 300-tick step
output bit-identical.

**B4. Features, SIMD, parallelism, time** · S · fork
A6, A7, A12: code behind removed features deleted, not just disabled.
→ *Accept:* A3(b) lint passes; no `rayon`, `web-time`, `std::time`, `target_feature` in
fork sources.

**B5. Sleeping and hidden state** · O · fork, `polytope-physics`
A13; remove Rapier's island sleeping; list every cross-step structure and show it is
rebuilt per step (SPEC §7.1).
→ *Accept:* `AUDIT.md` hidden-state table complete, each row "rebuilt" or "removed".

**B6. Transitive audit** · O · `vendor/` patches if any
A5, A6 on nalgebra, glamx/glam, simba, num-traits, arrayvec and the rest of the closure;
minimal `[patch.crates-io]` copies only where a reachable path fails.
→ *Accept:* the dependency audit passes on the fork's closure with no new deferral; every
patch logged in `VENDOR.md`.

**B7. Stateless step and the stacking replay test** · O · `polytope-physics` (sim, new)
Create `polytope-physics` (`no_std` + alloc, StrictF64, in `CRATE_CLASSES`); the
stateless step of SPEC §7.1 over a flat static floor; a scene of 10 dynamic boxes dropped
into a stack.
→ *Accept:* the scene's per-tick state hashes are bit-identical on three platforms; the
stack rests within 3 s (else escalate D-7); lint deferral D3 closed with zero fork
findings.

## Phase C — Addressing, formats, fluids (parallel with A4–B)

**C1. World addressing (Q8)** · O · `polytope-sim-core` (sim)
`WorldVoxel`, `WorldPos`, multi-chunk `World` over the layout's chunks, adjacency
offsets, reach across borders, `INPUT_VERSION = 2` with the SPEC §15 records and reject
codes; v1 decoding kept for the M1 log only.
→ *Accept:* every M1 edit test passes re-expressed in v2 with chunk 0; an edit 3 m across
a chunk border and across the torus seam is accepted; a `FillBox` across a border is
`CrossesChunk`; encode(decode(b)) == b for every accepted v2 stream (fuzzed).

**C2. Multi-chunk tree** · O · `polytope-sim-core`
Chunk node v2 (`0x15`) for physics worlds, world subtree over every layout chunk with
on-demand default nodes (SPEC §14.1).
→ *Accept:* a terrain-only world's roots equal `golden/roots.txt` unchanged; an untouched
chunk's v2 node equals the one computed by building it explicitly; a body's inclusion
path verifies against the world root.

**C3. Store layout 4** · S · `polytope-store` (determinism-relevant), `polytope-worldtool`
Records per `ChunkId`; body and payload records; layouts 1–3 refused with a message.
→ *Accept:* round trip of a 16-chunk world with edits in 3 chunks gives the saved root;
a layout-3 file is refused with the message; D4 crash test passes on layout 4.

**C4. Goldens and the soak** · O (procedure) + S · `polytope-worldtool`, CI (W7)
Re-record the F6 session as v2; regenerate `save.txt`, `edit_replay.log`,
`edit_replay.txt` **on the Windows reference platform** (ROADMAP §4.6); H2 soak walks a
scripted path through 25 chunks of one world.
→ *Accept:* all five M1 gates green on three platforms with the new goldens; each golden
commit explains its diff; the soak's path crosses ≥ 24 chunk borders.

**C5. Material table and water (Q11)** · S · `polytope-voxel`, `polytope-sim-core`
SPEC §9: phase table, water material, the three edit rule changes, invalid liquid density.
→ *Accept:* `roots.txt` unchanged; water place / mine / replace-by-solid each replay to
identical roots; a liquid voxel with density < 128 is `InvalidVoxel`; the density byte of a liquid is documented as its fill level (D-2 owner decision), and M2 writes only 255.

## Phase D — Terrain collision

**D1. Sim-side Surface Nets collider** · O · `polytope-physics::terrain`
SPEC §8.2: strict `f64`, border reads across sections and chunks, seam ownership, fixed
vertex and triangle order, liquid excluded.
→ *Accept:* the same section built from two write orders gives bit-identical collider
vertex arrays; no seam triangle is emitted twice or missing across a 4×4×4 section block
spanning a chunk border.

**D2. Collider cache and rebuild** · S · `polytope-physics`
SPEC §8.3: lazy build, invalidation set, same-tick ascending rebuild.
→ *Accept:* dropping the cache at a random tick leaves every later root identical; after
a `Mine` under a resting body, the body falls in that tick's step.

**D3. Field queries** · S · `polytope-physics::field`
SPEC §8.4.
→ *Accept:* `density_at` at voxel centres equals the stored density exactly; `phase_at`
matches the material table at 10⁵ random points; ray and cast results replay bit-identically.

**D4. Render/proxy agreement** · S · `polytope-bridge` tests (boundary: sees both)
Compare D1's vertices with `polytope-mesh` LOD 0 vertices for the same sections.
→ *Accept:* every vertex pair within 1e-4 m on a C5 test region of ≥ 200 surface sections.

## Phase E — Character controller

**E1. Walk** · O · `polytope-physics::character`
SPEC §10.1–10.4 over the fork's `KinematicCharacterController`.
→ *Accept:* on constructed terrain, a 0.6 m step climbs and a 0.65 m one does not; a 49°
slope climbs and a 51° one slides; walking downhill at 5 m/s stays grounded (snap); a
wall at 45° to the move slides, never stops dead.

**E2. Fly and swim** · S · `polytope-physics::character`
SPEC §10.5–10.6.
→ *Accept:* fly passes through a cave without touching solid; a character in placed water
enters swim, rises with `dir.y > 0`, exits at the surface with a jump, and all three
replay bit-identically.

**E3. Character state, bridge and client** · S · `polytope-physics`, `polytope-bridge`, `polytope-client`
`Body::Character` encoding (SPEC §14.2), `Actor` impl (reach origin at eye height,
capsule `overlaps`), snapshots with integer pose, client camera on the capsule.
→ *Accept:* encode/decode round-trips; `WouldBury` uses the capsule (a block beside the
capsule is accepted, one intersecting it rejected); the client runs on three platforms.

**E4. Delete the scaffold** · S · `polytope-sim-core`, `xtask`
Remove `src/player/` and its `POLICY_OVERRIDES` entry in the same merge as E1–E3 reach
`master` (D-6).
→ *Accept:* no file under `sim-core/src/player/`; no `player` entry in `POLICY_OVERRIDES`;
`grep -r "scaffold" crates/` finds no live code reference.

**E5. Sinking and tunnelling** · O (test design) + S
Headless tests on the C5 reference terrain.
→ *Accept:* capsule bottom within 5 cm of the D4 render surface at 10⁴ sampled grounded
ticks over hills, caves and overhangs; at terminal speed (55 m/s) in every axis direction
the capsule never ends a tick overlapping solid; walking all 8 directions across a chunk
border and the torus seam never snags or falls through.

## Phase F — Hitboxes (parallel with D, E, G; needs B7)

**F1. Primitives and encoding** · S · `polytope-physics::hitbox`
SPEC §11 primitives, `HitboxSet` (≤ 16), encoding in §14.2.
→ *Accept:* round-trips; a set of 17 is rejected at construction; every pose is a unit
quaternion within 1e-9.

**F2. Queries** · O · `polytope-physics::hitbox`
`overlap`, `sweep`, `ray`, ordering rule.
→ *Accept:* against a closed-form reference for capsule–capsule, sphere–box and
ray–capsule on 10⁵ seeded cases, hit/miss agrees exactly and distances agree to 1e-9 m;
shuffled body insertion gives identical result lists.

**F3. Query stream** · S · `polytope-worldtool`
Per-tick hitbox query results in the replay trace.
→ *Accept:* the stream is part of the trace and is compared by `replay --verify`.

## Phase G — Chunk entities

**G1. Voxel payload** · O · `polytope-voxel` or `polytope-physics` (sim)
SPEC §14.3 canonical payload.
→ *Accept:* random groups written in N random orders give one payload; designating the
same group by two different boxes gives one payload.

**G2. Greedy box decomposition** · S · `polytope-physics::entity`
SPEC §12.3; mass and inertia from the material table.
→ *Accept:* the boxes cover exactly the solid voxels (no gap, no overlap) for 10⁴ random
groups; > 64 boxes is `TooComplex`; output identical on three platforms.

**G3. `Promote`** · O · `polytope-sim-core`, `polytope-physics`
SPEC §12.1–12.2 validation and effect.
→ *Accept:* every reject reason has a test; a promoted 4×4×4 cube removes exactly 64
voxels and spawns one body whose payload hash matches G1; replays identically.

**G4. Dynamics and interaction** · O · `polytope-physics`
Chunk entities in the step; character impulses (SPEC §10.7).
→ *Accept:* a promoted cube falls, lands, rests; the character pushes it with bounded
impulse; both replay bit-identically.

**G5. Chunk migration** · S · `polytope-physics`, `polytope-sim-core`
SPEC §13.3 for characters and chunk entities; despawn below y = −512.
→ *Accept:* a body crossing a border moves between entity branches in that tick; inclusion
paths verify in the new chunk; a fall through a mined shaft despawns at the same tick on
three platforms.

**G6. Persistence and rendering** · S · `polytope-store`, `polytope-bridge`, `polytope-client`
Payload records; client meshes payloads with `polytope-mesh` and draws them at the
interpolated pose.
→ *Accept:* save → load with 64 entities gives the saved root and an identical next tick;
a promoted group is drawn where it is simulated (within 1 cm, headless check).

## Phase H — Gates and hardening

**H1. Physics replay gate** · O · `polytope-worldtool`, CI (W7)
SPEC §16 session, `worldtool physics-replay`, CI job `physics-replay-gate`, goldens made
on Windows.
→ *Accept:* gate green, blocking, required on `master`; a deliberately one-ulp-perturbed
gravity and a reversed pair sort each fail it with a diagnostic naming the first
divergent tick and `EntityId`.

**H2. Resume test** · S · `polytope-worldtool`
Save/load/continue at every 97th tick inside the gate.
→ *Accept:* every resumed run equals the uninterrupted run; a deliberately unhashed cache
(test hook) is caught.

**H3. Budgets** · S · `polytope-benches` (tooling)
Every SPEC §18 line, three platforms, in `BENCHMARKS.md`.
→ *Accept:* met, or a written analysis per miss.

**H4. Physics fuzz** · S · `polytope-worldtool`, nightly (W7)
Random promotions, pushes, edits under bodies, resumes.
→ *Accept:* running nightly, filing issues with seeds on failure.

**H5. Soak** · S · nightly (W7)
M1 soak plus 64 chunk entities and a walking character across 25 chunks.
→ *Accept:* two weeks of nightly green.

**H6. Sign-off** · O · `docs/m2/M2-COMPLETION.md`
→ *Accept:* every `VERIFICATION.md` §2 line ticked with evidence; §3 sign-offs recorded.

---

## Named deferrals (proposal)

| Deferral | Due | Why |
|---|---|---|
| Riding moving bodies | M6 | Needs platform velocity inheritance and authority rules |
| Demoting a chunk entity back to voxels | M5 | Belongs with prefab sockets and building |
| Fluid flow, fill levels, per-region water | M9 or a title decision | Minimal model is enough for swimmers (Q11) |
| VHACD or smooth entity colliders | Review at M5 | Only if boxy entity collision looks unacceptable |
| Hitbox broadphase | M6 | Only if combat-scale queries miss budget |
| Solver branch (persistent warm-start) | If D-7 falls back | Only if stateless stacking fails B7 |
| Seam blending for hot-inserted chunks | M7 (M1 deferral, unchanged) | — |

## Staffing (proposal)

W5 Physics: 2 O + 2 S. W3 Sim/Bridge takes C1–C3 (O + S). W1 World takes C5, G1.
W7 Tooling takes A3, C4 CI, H1, H4, H5. W2 Client takes E3/G6 client parts.
