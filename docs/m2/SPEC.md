# Polytope M2 — Physics

**Specification. Approved by the owner 2027-01-01 (`DECISIONS.md`).** Derived from engine
spec v1.0 §2, §4, §16, §18, §19 R15; `.claude/PROJECT.md` §3.2, §3.6, §3.11, §4, §5; the
owner direction "proven game techniques first" (`docs/roadmap/later-milestones.md`); and
the M1 kit and code as merged (`master` = `be2ef87`).

Anything the engine spec does not state is marked **proposal**. Where a proposal needs an
owner answer before code merges, it carries a `DECISIONS.md` id (**D-n**).

---

## 1. Problem statement

M1 built a deterministic world that things can stand in. M2 makes things stand in it:
a player capsule that walks, swims and flies against the voxel field, rigid bodies
promoted from voxel groups, and hitbox queries for M3 creatures and M6 combat. All of
it is consensus state.

Spec §4 names the tool: "**Rapier fork**, `f64` feature, determinism-audited: pinned
toolchain, nondeterministic iteration stripped, transcendentals replaced, broadphase
ordering fixed, bit-identical replay test." Spec §19 R15 names the risk: the audit
overruns. Mitigation: "Strict-`f64`; audit, don't rewrite."

What makes M2 hard:

1. **A physics engine has hidden state.** Contact caches, warm-start impulses,
   incremental BVHs, sleep timers, handle free-lists. None of it is in the M1 tree. If a
   tick depends on any of it, a save/load or an M8 single-tick re-run (spec §8.7)
   computes a different tick. §7 removes it.
2. **Third-party numerics.** Rapier, parry, nalgebra, glam and simba were written for
   speed and same-machine reproducibility, not cross-platform bit-identity. Every
   transcendental, `min`/`max`, SIMD path and unordered container is a suspect.
3. **Two surfaces must agree.** The player stands on the collision proxy and sees the
   render mesh. M1's scaffold used binary occupancy while the mesher draws the 128
   isosurface, and the player visibly sank (ticket H-SINK). Collision must follow the
   same isosurface, computed in the sim, never taken from the mesh (invariant 12).

## 2. Scope

| Area | Deliverable |
|---|---|
| Rapier fork | Vendored, pinned, audited `rapier3d-f64` + `parry3d-f64`; lint-clean as sim code (§6, §7) |
| Terrain collision | Per-section colliders extracted in the sim from the density field (§8) |
| Fluids | Material phase table; water material; queryable fluid presence (§9) |
| Character | Capsule character controller: walk, fly, swim; step offset, slope limit, ground snap, wall slide (§10) |
| Hitboxes | Capsule / box / sphere primitives; deterministic overlap, sweep and ray queries (§11) |
| Chunk entities | Voxel group → rigid body with a deterministic convex-decomposition collider (§12) |
| World addressing | Chunk id + chunk-local coordinates in the input log and state; multi-chunk worlds (§13) |
| State | New hashed state with canonical versioned encodings (§14) |
| Gates | Physics replay gate, resume test, three platforms (§16) |
| Scaffold | `crates/polytope-sim-core/src/player/` deleted (§10.8) |

## 3. Non-goals

Joints, ragdolls, vehicles, cloth, destruction inside members (spec §4: "Structural
failure happens at prefab sockets (§6), not via stress simulation") · fluid flow or
fluid dynamics · creatures (M3; M2 ships the controller and hitboxes they will use) ·
combat (M6) · networking and chunk authorities (M7) · fixed-point quantization of
positions for circuits (M8, spec §2 "Boundary") · riding moving bodies · demoting a chunk
entity back into voxels · a new broadphase for hitboxes. **Proposal:** each of these is a
named deferral (`PLAN.md`, end).

## 4. Vocabulary

| Term | Meaning |
|---|---|
| **Body** | A simulated rigid object with an `EntityId`: a character or a chunk entity |
| **Character** | A body moved by the character controller (kinematic), never by the solver |
| **Chunk entity** | A dynamic body promoted from voxels (spec §4); it owns a voxel payload |
| **Collider** | A parry shape in the physics world. Terrain colliders are per **section** |
| **Proxy** | The collision shape standing in for something drawn (capsule for a player) |
| **Hitbox** | A query-only shape attached to a body; never in the solver |
| **Step** | One physics advance, exactly once per 30 Hz tick, `DT = 1/30` |
| **Fork** | Our vendored copy of Rapier and parry (§6) |
| **Handle** | Rapier's arena index. Never identity (invariant 18) |

"Chunk" is 1024 m, "section" 32 m, as in M1. A *chunk entity* is named after the spec
§4 term; it is not a chunk.

## 5. Numerics and domains

- Physics, collision, character and hitboxes: **strict `f64`** (spec §2), the M0
  permitted-operation set (`crates/polytope-f64/src/lib.rs`): `+ − × ÷`, `sqrt`,
  comparisons, sign operations, `to_bits`/`from_bits`, exact casts, `polytope-f64`
  functions. Nothing else.
- Added to the forbidden list for M2 (**proposal**, D-11): `f64::min`, `max`, `clamp`,
  `minimum`, `maximum` (Rust leaves the sign of a zero result unspecified when the inputs
  compare equal), `powi` (precision unspecified), `powf`, `hypot`, `cbrt`, `exp_m1`,
  `ln_1p`, `sin_cos`, `to_radians`/`to_degrees`, `rem_euclid`, `%` on floats. `polytope-f64`
  provides `min`, `max`, `clamp` with a defined zero sign, and `floor`, `ceil`, `trunc`,
  `round_half_even` for `no_std`.
- **No non-finite value in hashed state.** NaN bit patterns differ between x86-64 and
  aarch64 (default NaN sign), so a NaN hashed by `to_bits` forks the world even when both
  platforms "computed NaN". Every body state is checked before hashing (§7 A11).
- Presentation reads positions as integers (`EntitySnapshot.pos`, `1/2^16` m, as M1) and
  rotations as integer quaternions (**proposal**: `i32` components, `1/2^30`). The client
  converts to `f32`.
- Fixed-point `Fx` does not enter physics. Quantization for circuits is M8.

## 6. The Rapier fork

### 6.1 Location — vendored crates (**proposal**, D-3)

```
vendor/rapier3d-f64/    package polytope-rapier3d, lib name rapier3d
vendor/parry3d-f64/     package polytope-parry3d,  lib name parry3d
vendor/VENDOR.md        upstream repo, tag, commit SHA, date, local patch log
```

Vendored workspace members, not a git submodule, because:

- **Review.** The audit is hundreds of edits to upstream source. In a submodule they live
  in another repository and never appear in `git diff master...branch`, so the §4.4
  verifier cannot see them.
- **Lint.** `cargo xtask lint-determinism` scans workspace members' sources
  (`linted_crate_dirs`). A vendored member is scanned with no new mechanism.
- **Worktrees and CI.** Every agent works in its own worktree; submodules need
  `git submodule update` per worktree and `submodules: recursive` in every CI job. One
  forgotten step builds the wrong physics.
- **Divergence is the point.** After the audit the fork is not upstream-trackable anyway;
  upstream fixes come in as reviewed cherry-picks (§6.4).

The first commit is upstream's source byte for byte (so the audit diff is exactly our
change); the second renames packages and wires features.

### 6.2 Version (**proposal**, D-4)

- `rapier3d-f64 = 0.36.1`, `parry3d-f64 = 0.31.1`: the newest releases on crates.io on
  2027-01-01. Rapier's `rust-version` is 1.86, inside the repo pin 1.95.0.
- Pin the upstream **git tag commit SHA** in `VENDOR.md`, not just the version.
- Features: `default-features = false`; rapier `dim3, f64, alloc`; parry `dim3, f64,
  alloc`. Never `std`, `parallel`, `simd-*`, `simd8`, `profiler`, `serde-serialize`,
  `debug-render`, `rkyv`, `bytemuck`. Enforced by lint (PLAN A3).
- Upstream's `enhanced-determinism` feature is the starting point for the audit, not the
  end, and is **not enabled**: it routes transcendentals to the `libm` crate
  (`simba/libm_force`, `glamx/libm`) and forces `glamx/scalar-math`. We enable
  `glamx/scalar-math` directly and replace `libm` with `polytope-f64` (spec §2: "No
  platform libm. In-repo CORDIC/LUT").

### 6.3 What else is forked (**proposal**, D-5)

- **parry: forked** (with Rapier). It holds the shapes, queries, BVH, contact generation
  and the character controller's shape casts: most of the audit surface.
- **nalgebra, glamx/glam, simba, num-traits: not forked.** They are used as-is unless
  the transitive audit (PLAN B6) finds a reachable `mul_add`, libm call, SIMD path or
  unordered iteration. Then the minimum fix goes in a `[patch.crates-io]` vendored copy
  under `vendor/`, logged in `VENDOR.md`.
- Only `polytope-physics` may depend on the fork crates (lint, PLAN A3).

### 6.4 Updating the fork

An upstream change enters as a single reviewed cherry-pick with a `VENDOR.md` entry. It
is a determinism event: full three-platform gate run before merge, like a toolchain bump.
No wholesale re-vendoring during M2.

### 6.5 `polytope-f64` becomes `no_std` (**proposal**, D-11)

The fork runs in sim crates, which are `no_std` + alloc (PROJECT §2). `polytope-f64`
today needs `std` for `f64::sqrt`. M2 makes it `no_std` with a **software
correctly-rounded `sqrt`** (integer digit-by-digit on the 53-bit significand, fixed
iteration count), tested bit-for-bit against hardware `sqrt` on the existing golden
table plus 10⁸ seeded random inputs and every edge class (zero signs, subnormals, max,
powers of four). Once it lands, the scaffold's private Newton `sqrt` disappears with the
scaffold.

## 7. Determinism audit rules

The fork is **sim code**: class `Sim`, policy `StrictF64` over both crate roots, full
lint, dependency audit. Findings are fixed in source; never `#[allow]`, never a lint
exemption (ROADMAP §2.4).

| Rule | Requirement |
|---|---|
| A1 Lint | Zero findings in `vendor/rapier3d-f64` and `vendor/parry3d-f64` under the StrictF64 policy |
| A2 Containers | No iteration over `HashMap`, `HashSet`, `hashbrown`. `IndexMap` only where insertion order is shown to be a function of sorted input; otherwise `BTreeMap` or sorted `Vec` |
| A3 Transcendentals | Every `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `ln`, `log*`, `powf`, `powi`, `hypot`, `cbrt` in reachable code goes through `polytope-f64`, or is removed |
| A4 Float ops | §5 forbidden list. `min`/`max`/`clamp` through `polytope-f64` |
| A5 FMA | No `mul_add` in the fork or its normal-dependency closure |
| A6 SIMD | `glamx` with `scalar-math`; no `simd-*` feature; no `#[cfg(target_feature)]` path reachable in sim builds |
| A7 Parallelism | No `parallel` feature, no rayon, no threads in the closure |
| A8 Ordering | Every order that reaches results is a sort by stable key: `EntityId`, section index, pair `(lo, hi)`. Float keys sort by `total_cmp` with an id tie-break, so keys are unique and `sort_unstable` is safe |
| A9 Broadphase | Candidate pairs are emitted sorted by `(lo EntityId, hi EntityId, collider index)` before the narrow phase, whatever the BVH's internal order |
| A10 Handles | Handles are never hashed, persisted, compared across ticks, or exposed outside `polytope-physics`. `EntityId → handle` is rebuilt every step |
| A11 Finiteness | After every step, every body's position, rotation, velocities are finite and the rotation has norm within `1e-9` of 1 (renormalized with `polytope-f64`). A non-finite body is reset deterministically: pose of the previous tick, zero velocity, and a `PhysicsFault` record in tick output (not hashed) |
| A12 Time and randomness | No clock, no `web-time`, no RNG in the fork. Any randomness (none expected) comes from `polytope-rng` with a purpose tag |
| A13 Sleeping | Rapier's island sleeping is removed. No sleeping in M2 (D-14); adding it later is hashed body state and a `Body` version bump |
| A14 Stateless step | §7.1 |

### 7.1 The stateless step (**proposal**, D-7)

**The physics step is a pure function of the hashed state and the tick's input.** Each
tick `polytope-physics`:

1. Builds fresh Rapier sets from hashed state, bodies in ascending `EntityId`, terrain
   colliders in ascending `(ChunkId, SectionIndex)`. Collider *shapes* come from a
   derived cache (§8.3); inserting a cached `SharedShape` is cheap.
2. Runs the character controller for each character in ascending `EntityId` (§10).
3. Steps the solver once with fixed `IntegrationParameters` (§10.7 constants).
4. Writes back pose and velocities, validates (A11), drops every Rapier structure.

Consequences: no warm-starting across ticks, no persistent contact graph, no incremental
BVH history, no handle reuse history. Resume-from-save and the M8 single-tick re-run are
correct by construction. Cost: stacks settle worse without warm-starting; compensate
with solver iterations, measured in PLAN B7. If B7 shows a 10-box stack does not come to
rest within 3 s, the fallback is a persistent pipeline plus a hashed **solver branch**
(contact pairs sorted by pair key, with their impulses) — a `DECISIONS.md` D-7 amendment,
not a silent change.

## 8. Collision from the voxel density field

### 8.1 Rule

Terrain collision derives from the sim-domain density field (PROJECT §3.2, invariant 12).
It never reads `polytope-mesh`, never reads the LOD, never reads anything `f32`. No sim
crate depends on `polytope-mesh` (M1 static check, unchanged).

### 8.2 Representation (**proposal**, D-8)

**A per-section triangle mesh extracted in the sim, in strict `f64`, by the same Surface
Nets rule the mesher uses** (SPEC M1 §9.2): surface at density 128; vertex per cell at the
mean of its edge crossings, crossing position by linear interpolation of density; one
voxel border read from neighbouring sections, across chunk borders through the adjacency
graph. It is a second, independent implementation in `polytope-physics::terrain`, not
the render mesh and not a dependency on `polytope-mesh`; it only shares the rule. LOD 0
only.

Because both implementations follow one rule on one field, the capsule rests on the
surface the player sees, to `f32` rounding. PLAN D4 tests that.

Rejected alternatives: a heightfield (no caves or overhangs); parry's `Voxels` shape
(binary cubes, disagrees with the drawn 128 surface by up to half a voxel on slopes, the
H-SINK bug again); a custom SDF shape (new contact generation to audit, the "rewrite"
R15 warns against).

Details:

- parry `TriMesh` with `FIX_INTERNAL_EDGES`. Section seams: a section's collider owns the
  quads of cells whose minimum corner lies inside it, so each seam is emitted once and
  shared vertices are bit-identical on both sides.
- Vertex and triangle order: fixed scan order x, then z, then y (M1 §6.3), quads split on
  a fixed diagonal.
- Material phase (§9): only `Solid` voxels contribute density. A liquid or empty voxel
  is density 0 for collision.
- An all-solid or all-empty section with equally uniform neighbours has no collider.

### 8.3 Collider cache

- The cache maps `(ChunkId, SectionIndex)` to a shape. It is **derived state**: not
  hashed, not saved, a pure function of the voxels. Dropping it at any tick must not
  change any root (VERIFICATION §1.3 "cache drop").
- Built lazily for every section that the swept AABB of any body, expanded by 1 m
  (**proposal**), touches.
- An edit invalidates its section and the neighbours whose border it reads (the same set
  as M1's remesh set). Invalidated colliders are rebuilt **in the tick that applied the
  edit**, after edits, before the step, in ascending order.

### 8.4 Field queries

`polytope-physics::field`, all strict `f64`, all deterministic, used by the controller,
hitboxes and (through the bridge, read-only) M3 foot IK:

| Query | Result |
|---|---|
| `density_at(p)` | Trilinear density of the solid field at `p` |
| `phase_at(p)` | `Empty \| Solid \| Liquid` of the voxel containing `p` |
| `fluid_depth(p)` | Metres of contiguous liquid above `p` (bounded scan, 64 m) |
| `ray_terrain(origin, dir, max)` | First hit against terrain colliders |
| `cast_terrain(shape, pose, motion)` | First time of impact of a shape against terrain |
| `overlaps_solid(shape, pose)` | Whether a shape intersects terrain |

## 9. Fluids — minimal model (**proposal**, D-2; closes ROADMAP Q11)

Spec v1.0 has no fluid model. PROJECT §3.11 asks for "a water material and per-voxel or
per-region water presence that the sim can query", and "materials stay a table
(MaterialId), never a boolean".

- **Material table** in `polytope-voxel` (`material.rs`): a compiled-in, versioned
  (`MATERIAL_TABLE_VERSION = 1`) table `MaterialId → { phase, mass_density }`.
  `phase ∈ { Empty, Solid, Liquid }`; `mass_density` in kg/m³, `u32`. Material 0 is
  `Empty`. Every M1 material (1–5) is `Solid`, so no M1 root moves. Unknown ids are
  `Solid`.
- **Water** = `MaterialId(6)`, `Liquid`, 1000 kg/m³. A water voxel has density ≥ 128
  (full); density below 128 with a liquid material is invalid (`InvalidVoxel`).
- **Presence** is per voxel: the voxel's material phase. No per-region field, no fill
  level.
- **Static.** No flow, no pressure, no spreading. Water stays where placed.
- **Edits.** `Place` of water into an empty voxel is allowed. `Place` of a solid into a
  liquid voxel replaces it (the liquid is not `Occupied`). `Mine` of a liquid clears it.
  These are input-contract changes (M1 Q4), recorded in the input version (§15).
- **Worldgen unchanged.** The reference stack does not generate water, so `roots.txt`
  does not move. A sea-level reference stage is a separate, later `StackId`.
- **Presentation.** The bridge hands the client the phase table; the client draws liquid
  as a separate flat translucent surface and the terrain mesher skips liquid. No sim rule
  in presentation.

## 10. Character controller

Owner direction: "a capsule character controller against the voxel density field, with a
step offset and a slope limit, plus ground snapping and sliding along walls (the
kinematic character controller pattern, also in Rapier's `KinematicCharacterController`)".

### 10.1 Approach

Use the fork's `KinematicCharacterController` (audited with the rest), driven by our
mode logic. Proven technique first; no home-grown controller.

### 10.2 Proxy

Upright capsule, never rotates. **Proposal** (D-10) player constants, equal to the M1
scaffold's body so M1 feel carries over:

| Constant | Value |
|---|---|
| radius | 0.3 m |
| total height | 1.8 m (segment half-height 0.6 m) |
| eye height | 1.6 m above the capsule bottom |
| skin offset (`KinematicCharacterController::offset`) | 0.01 m |
| step offset (autostep max height) | 0.6 m; min width 0.2 m; dynamic bodies not stepped on |
| slope limit (max climb angle) | 50° |
| slide angle (min slope that slides) | 50° |
| ground snap distance | 0.3 m |
| walk speed / fly speed | 5 m/s / 20 m/s (M1) |
| swim speed | 3 m/s |
| gravity | 28 m/s² (M1); jump speed 9 m/s → apex 1.45 m, clears a 1 m placed block |
| terminal speed | 55 m/s (M1) |
| collide-and-slide iterations | fixed: 4 |

Capsule dimensions are per-body state, so M3 creatures set them from the genome
(vivarium-contract §2: step offset = max step-up, slope limit = max slope).

### 10.3 Resting surface

The capsule's bottom rests on the **density isosurface at 128** (§8.2), plus the skin
offset. Acceptance (**proposal**, owner number from H-SINK): the capsule bottom is within
**5 cm** of the render mesh's surface at the same x/z on flat ground and slopes up to the
slope limit.

### 10.4 Walk

Per tick: desired horizontal velocity from intent (M1 `Move.dir`, `i8` per axis, 127 =
full speed); vertical velocity integrates gravity (semi-implicit Euler); jump sets
vertical velocity when grounded; `move_shape` with the desired translation; grounded
flag, ground normal and slide come from the controller's result; snap to ground when the
previous tick was grounded and the fall is within the snap distance.

### 10.5 Fly

No gravity, no snap, no autostep; intent drives all three axes at fly speed; collide and
slide. Fly is a mode set by command (§15), not a toggle.

### 10.6 Swim

Entered automatically when the voxel at the capsule centre is `Liquid`; left when it is
not. In water: gravity scaled by 0.2, velocity damped by a fixed per-tick factor
(**proposal** 0.85), vertical intent (`dir.y`) swims up and down at swim speed, jump at
the surface gives a fixed exit impulse. Buoyancy is that scaled gravity, not a volume
integral: game-grade. Collide and slide as walk, without snap.

### 10.7 Dynamic bodies

Characters are kinematic. Contacts with chunk entities apply the fork's character
collision impulses, bounded per tick (**proposal**: 5 kN·s), in ascending `EntityId` of
(character, body). Characters are not pushed by dynamic bodies beyond depenetration.
Riding a moving body is a named deferral.

### 10.8 The M1 scaffold (**proposal**, D-6)

`crates/polytope-sim-core/src/player/` and its `POLICY_OVERRIDES` entry are **deleted in
the same merge that lands the controller** (PLAN E4), once the controller meets its
acceptance on its branch. No period where both exist on `master`, no feature flag.
`Actor` (reach origin, `overlaps` for `WouldBury`) moves to the character component;
`overlaps` becomes an exact capsule-versus-voxel-box test.

## 11. Hitboxes

Consumed by M3 (per-bone hitboxes) and M6 (hit detection). M2 ships primitives, queries,
encoding and tests; it does not ship combat.

- **Primitives:** `Capsule { a, b, radius }`, `Box { half_extents }`, `Sphere { radius }`,
  each with a local pose (translation `[f64; 3]`, rotation unit quaternion `[f64; 4]`)
  relative to its body.
- **Set:** a body owns an ordered `HitboxSet`, at most 16 entries (**proposal**, matching
  the M3 budget), each with a `u32` layer mask and a `u8` tag. Posing is M3's job; M2
  poses from the body transform only.
- **Queries** (`polytope-physics::hitbox`):

| Query | Input | Output |
|---|---|---|
| `overlap` | a shape + pose, layer mask | hit list |
| `sweep` | a shape, start pose, translation | hit list with time of impact in `[0, 1]` |
| `ray` | origin, unit direction, max length | hit list with distance |

- **Order:** results sorted by `(toi or distance by total_cmp, EntityId, hitbox index)`.
  Exact ties are kept, in that order; a consumer needing one hit takes the first.
- **Pair tests** use the fork's parry queries (audited), never the solver.
- **No broadphase (proposal, D-18):** brute force over bodies in ascending `EntityId`,
  AABB-rejected first. M2 scale (≤ 64 hitbox sets in a query radius) does not need one.
- Hitboxes are state: hashed with their body (§14).

## 12. Chunk-entity promotion

Spec §4: "a player-designated voxel group becomes one rigid body with a precomputed
convex-decomposition collider."

### 12.1 Designation (**proposal**, D-13)

`Promote { actor, min, max }` (§15) names an inclusive box. The group is every `Solid`
voxel in the box. Validation, in order, after the M1 edit checks 1–6 (reach covers the
whole box): the box lies in one chunk (`CrossesChunk`); the group is non-empty
(`NothingToPromote`); the group has at most `MAX_ENTITY_VOXELS = 4096` voxels and the box
at most 16³ (`VolumeTooLarge`); the group's collider fits the box budget
(`TooComplex`, §12.3); the resulting body does not overlap a character
(`WouldBury`).

### 12.2 Effect

In one tick, in input-log order: the group's voxels are set to empty in the voxel branch
(materialize-on-edit as M1); a new entity is spawned with its payload, a pose whose
translation is the group's centre of mass and whose rotation is identity, and zero
velocity. The terrain colliders of the affected sections rebuild in the same tick (§8.3).

### 12.3 Collider — integer greedy boxes (**proposal**, D-9)

The collider is a compound of axis-aligned cuboids produced from the payload by a greedy
merge in fixed scan order (x, then z, then y): extend in x while solid and unclaimed,
then z, then y. Integer arithmetic only; each box is convex, so the compound is a convex
decomposition, exact and deterministic by construction. Cap: 64 boxes (**proposal**); a
group needing more is rejected `TooComplex`.

The collider is a **pure function of the canonical payload**: derived, cached, not
hashed. Mass and inertia come from the material table's `mass_density` summed per voxel
in scan order (integers, then one conversion to `f64`).

Rejected: parry's VHACD (iterative float voxelization and clustering, hash containers,
much larger audit surface, seconds per call). Smooth-looking entities with boxy colliders
are within game-grade tolerance; the render mesh of the payload is Surface Nets
(presentation).

### 12.4 Simulation

Dynamic body in the solver; collides with terrain, other chunk entities and characters.
Crossing a chunk border moves it to the destination chunk's entity branch at the end of
the tick (§13.3). Falling below y = −512 despawns it deterministically.

## 13. World addressing across chunks (**proposal**, D-1; closes ROADMAP Q8)

### 13.1 Coordinates

```rust
struct WorldVoxel { chunk: ChunkId /* u64 */, local: VoxelCoord /* M1 chunk-local */ }
struct WorldPos   { chunk: ChunkId, local: [f64; 3] /* chunk-local metres */ }
```

Every input-log coordinate and every persisted position names its chunk. The chunk-local
part keeps M1's frame and bounds unchanged (`x, z ∈ [0, 1024)`, `y ∈ [−512, 512)`).

### 13.2 Neighbours

Chunk adjacency comes from the world layout (M1 Q1, `worldgen/src/layout.rs`: 4×4
torus). Offsets between adjacent chunks are multiples of 1024 m, exact in `f64`. Reach is
measured after translating the target into the actor's chunk frame; a target in a
non-adjacent chunk is rejected `NotAdjacent`. A `FillBox` or `Promote` must lie in one
chunk (`CrossesChunk`).

### 13.3 Home chunk

A body belongs to the chunk containing its position at tick end (spec §8.2 "Home
authority = the chunk the player's body is in"). When it crosses, its local position is
re-expressed in the new chunk's frame (subtract the offset: one deterministic rounding,
identical everywhere) and its entity leaf moves to the new chunk's entity branch. The
physics step runs in the frame of the lowest `ChunkId` touched by the simulation bubble
(**proposal**); neighbours' colliders and bodies are translated by exact offsets.

## 14. Hashed state

All encodings hand-written, little-endian, versioned, no serde (invariant 16). Floats as
`to_bits` after the A11 finiteness check.

### 14.1 Tree

```text
entity leaf     unchanged construction (M0); component = Body (below)
chunk node      H(0x14 || ...) terrain-only worlds, unchanged (M1)
chunk node v2   H(0x15 || chunk_id_le u64 || entity branch || voxel branch || deposit branch)
world           H(0x03 || tick || entity_count || subtree over chunk nodes, ascending ChunkId)
```

- A world built with physics uses the `0x15` node, fixed at construction, the way M1
  fixed `0x14` vs M0's node (`sim-core/src/hash.rs`). Terrain-only worlds keep `0x14`, so
  the **worldgen gate golden `roots.txt` does not change** (D-12).
- `0x15` binds the real `ChunkId` instead of M0's notional `CHUNK_INDEX = 0`.
- The world subtree covers **every chunk of the layout**. An untouched chunk's node is
  its generated default (empty entity and deposit branches, default voxel branch),
  computed on demand and cached, as M1 C7 does for sections.
- Tags `0x16`–`0x1F` reserved for M2 (solver branch if D-7 falls back).

### 14.2 `Body` component (entity leaf payload), version 1

```text
version u8 = 1, kind u8 (1 = Character, 2 = ChunkEntity), then:
common      pos [f64;3] local, rot [f64;4] (x,y,z,w), linvel [f64;3], angvel [f64;3],
            hitbox_count u8, hitboxes (below)
Character   radius f64, half_height f64, step f64, slope_limit_cos f64, snap f64,
            mode u8 (0 walk, 1 fly, 2 swim), grounded u8, ground_normal [f64;3],
            intent dir i8 x3, jump u8
ChunkEntity payload_hash [u8;32] (BLAKE3 of the canonical payload, §14.3)
hitbox      kind u8 (1 capsule, 2 box, 3 sphere), local pos [f64;3], local rot [f64;4],
            params [f64;3] (capsule: half_height, radius, 0; box: half extents;
            sphere: radius, 0, 0), layer u32, tag u8
```

The chunk entity's payload itself is persisted with the entity (store record, §14.4) and
hashed through `payload_hash`. Its collider, mass properties and render mesh are derived.

### 14.3 Chunk-entity voxel payload, version 1

```text
version u8 = 1, dims u8 x3 (1..=16 each), origin offset i32 x3 (min corner relative to
the body's centre-of-mass voxel), then the M1 canonical section rules applied to the
dims box: palette by first occurrence in x, z, y scan order, unused entries removed,
minimum bit width, uniform collapse.
```

The box is the tight AABB of the group, so two designations of the same group (different
`min`/`max`) give the same payload (VERIFICATION §1.6).

### 14.4 Persistence

- Store layout version 4 (**proposal**): records keyed by `ChunkId` for every chunk that
  has state; a body record per entity; payload records. Layouts 1–3 are refused with a
  message, as Q15 did for layout 2.
- Load = M1 load per chunk, then bodies in ascending `EntityId`. The loaded world root
  equals the saved one; the next tick equals the uninterrupted run's next tick
  (**resume test**, §16).

## 15. Input commands

`INPUT_VERSION = 2` (M1 is 1; version 1 logs stay decodable for the M1 replay tool only,
PLAN C1). Integers only (invariant 11). Record layout extends M1 `edit.rs`:

| Kind | Command | Payload |
|---|---|---|
| 0x01 | `SetVoxel` | actor u64, at WorldVoxel, material u16, density u8 |
| 0x02 | `Mine` | actor u64, at WorldVoxel |
| 0x03 | `Place` | actor u64, at WorldVoxel, material u16 |
| 0x04 | `FillBox` | actor u64, min WorldVoxel, max WorldVoxel (same chunk), material u16, density u8 |
| 0x05 | `Promote` | actor u64, min WorldVoxel, max WorldVoxel (same chunk) |
| 0x10 | `Move` | actor u64, dir i8 x3, flags u8 (bit 0 jump) — unchanged |
| 0x12 | `SetMode` | actor u64, mode u8 (0 walk, 1 fly) — replaces `0x11 ToggleFly` |

`WorldVoxel` on the wire: `chunk u64, x i32, y i32, z i32`. `SetMode` replaces the
toggle because an idempotent command survives duplication and loss at M6/M7; a toggle
does not. Swim is never commanded (§10.6).

New `RejectReason` codes, assigned once: `NotAdjacent = 12`, `CrossesChunk = 13`,
`NothingToPromote = 14`, `TooComplex = 15`, `UnknownChunk = 16`, `InvalidMode = 17`.

## 16. Gates

M0's two, M1's three, plus:

- **Physics replay gate.** A recorded session replays to bit-identical per-tick world
  roots, rejection streams, `PhysicsFault` streams and hitbox-query result streams on
  x86-64 Linux, x86-64 Windows, aarch64 macOS, against a golden made on the Windows
  reference platform (ROADMAP §4.6). The session: walk across a chunk border and across
  the torus wrap seam, climb steps at the step offset, fail at a slope above the limit,
  fly through a cave, place water and swim, promote a 4×4×4 group, push it, drop 10
  promoted boxes into a stack, run a fixed set of hitbox queries every tick.
- **Resume test**, inside the gate: save at tick N, load, continue; every root after N
  equals the uninterrupted run. N is every 97th tick of the session (**proposal**).

"If a gate goes red, fixing it is the only work that happens" (`.claude/CLAUDE.md`).

## 17. Crates

| Crate | Class | Contents |
|---|---|---|
| `polytope-physics` | sim, `no_std` + alloc, StrictF64 policy | Stateless step, terrain colliders, field queries, character controller, hitboxes, chunk entities, `Body` encoding |
| `polytope-rapier3d` (`vendor/rapier3d-f64`) | sim, StrictF64 | Fork |
| `polytope-parry3d` (`vendor/parry3d-f64`) | sim, StrictF64 | Fork |
| `polytope-f64` | sim, becomes `no_std` | + software `sqrt`, `min`/`max`/`clamp`, rounding |
| `polytope-voxel` | sim | + material table |
| `polytope-sim-core` | sim | − `player/`; multi-chunk world; `INPUT_VERSION` 2; `WorldVoxel` |
| `polytope-worldtool` | sim (std) | + `physics-replay`, resume test, physics goldens |
| `polytope-store` | determinism-relevant | layout 4 |
| `polytope-bridge` | boundary | physics systems in the schedule; snapshots with rotation; phase table to client |
| `polytope-client` | presentation | capsule camera, water surface, chunk-entity rendering |

Dependency direction: `polytope-physics` → `sim-core`, `voxel`, `f64`, fork. `sim-core`
stays generic over its component type and never depends on physics. The bridge and
worldtool assemble the schedule.

## 18. Budgets — all **proposals** (D-17)

Single core, reference machine, release build. Measured, not designed for; a bad miss
triggers review, not heroics (M1 §15).

| Metric | Target |
|---|---|
| Physics step, 1 character + 64 chunk entities at rest on terrain | < 4 ms |
| Physics step, 1 character + 512 chunk entities (M0 §9 body budget) | < 20 ms |
| Sim tick total, walking + 1 edit + 64 entities | < 10 ms (30 Hz tick = 33 ms) |
| Terrain collider extraction, one surface section | < 1 ms |
| Collider rebuild after a single-voxel edit (section + border neighbours) | < 3 ms, same tick |
| Character controller move | < 0.2 ms |
| Hitbox overlap or sweep, 64 sets in range | < 50 µs |
| Promotion of 4096 voxels (payload + decomposition + spawn) | < 5 ms |
| Collider cache memory, simulation bubble (64 m) | < 64 MB |
| 10-box stack at rest | within 3 s of the last drop |
| Save/load with 512 entities | < 1 s added to M1's numbers |
