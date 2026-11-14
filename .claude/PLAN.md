# Polytope M1 — Plan

Ordered tasks. Each has its own acceptance criterion; do not proceed past a task whose
acceptance is unmet. Estimated **7 months**.

Phases are ordered by dependency. Tasks within a phase parallelize across developers.
Phase G (UI) is independent of everything but A and can run alongside B–F throughout.

---

## Phase A — Groundwork (weeks 1–2)

**A1. Crate skeleton**
Add `polytope-voxel`, `-worldgen`, `-store`, `-mesh`, `-ui`, `-bridge`, `-client`, and a
`polytope-worldtool` CLI, with classes and dependency edges per `SPEC.md` §14.
→ *Accept:* workspace builds; the layering lint recognizes the four crate classes and
names `polytope-bridge` as the sole permitted sim↔presentation crossing.

**A2. Lint extensions**
Extend `lint-determinism` for the M1 invariants that are statically checkable:
- no Bevy dependency edge into any sim crate
- no serde derives on types in sim crates
- no third-party noise crate in any sim crate
- any crate depending on both a sim and a presentation crate, other than `-bridge`,
  fails the build
→ *Accept:* positive and negative fixtures for each new rule; all block merge.

**A3. Bevy pin**
Choose and pin an exact Bevy version. Record it and the upgrade procedure in the README.
→ *Accept:* `Cargo.lock` pins it; README documents it; CI builds the client on all three
platforms.

**A4. Vocabulary sweep**
Add a lint or CI grep rejecting the word "chunk" in identifiers within `polytope-mesh`
and `polytope-voxel` section code, where "section" is meant.
→ *Accept:* the check runs in CI. Crude is fine — the goal is catching the habit early.

---

## Phase B — Voxel model (weeks 2–8)

**B1. Voxel and section types**
`Voxel { material, density }`, uniform / paletted / dense representations, transitions
on write. Material 0 implies density 0, enforced.
→ *Accept:* unit tests for every representation transition in both directions; invalid
voxels are rejected.

**B2. Canonical form**
Canonicalization per `SPEC.md` §6.3 with a dirty-flag cache.
→ *Accept:* property test — for random voxel content written in random orders, the
canonical encoding is identical; one-entry palettes always collapse to uniform; unused
entries are always removed.

*This is the test most likely to catch a real bug in M1. Make it adversarial: shuffle
write order, overwrite and restore values, grow and shrink the palette.*

**B3. Section hashing and the voxel branch**
BLAKE3 over canonical encoding; fixed-depth-15 sparse Merkle over section index; path
recomputation on dirty.
→ *Accept:* single-voxel edit rehashes only the path to the root; inclusion path for one
section verifies against the chunk root and the world root.

**B4. Chunk subtree integration**
Extend M0's chunk subtree with voxel and deposit branches per `SPEC.md` §6.4.
→ *Accept:* M0 entity-branch tests still pass unchanged; world root covers all three
branches; M0 cross-platform gates stay green.

**B5. Edit operations**
`SetVoxel`, `Mine`, `Place`, `FillBox` applied in the sim, input-log driven, fixed scan
order, materialize-on-first-edit, deterministic rejection records.
→ *Accept:* edits replay to identical roots; out-of-reach and invalid edits reject
identically on replay; `FillBox` above the declared maximum volume rejects.

---

## Phase C — Worldgen (weeks 3–12)

**C1. OpenSimplex2 in strict `f64`**
2D and 3D, in-house. Gradient selection via `polytope-rng` Bulk path. No transcendentals.
→ *Accept:* bit-identical output across all three platforms over a fixed sample grid;
passes the M0 `f64` permitted-operation audit.

**C2. Periodic sampling**
Horizontal periodicity with period equal to the world's initial extent (4D torus
embedding, or lattice-periodic variant if measured faster).
→ *Accept:* samples at `x` and `x + period` are bit-identical; a mesh across the wrap
seam shows no discontinuity.

**C3. Fractal stacks**
fBm, ridged, domain warp — fixed octave counts declared per stack.
→ *Accept:* cross-platform bit-identical; no adaptive octave logic anywhere.

**C4. Descriptors and the density pipeline**
`ChunkDescriptor` per `SPEC.md` §7.4, including the reserved blend-profile field.
Pipeline of pure stages; single declared quantization boundary per stack,
round-half-to-even.
→ *Accept:* worldgen is callable only as `f(descriptor, section_index)`; moving a chunk
in the adjacency graph does not change its generated content.

**C5. Reference stages**
Heightfield, 3D caves, overhang warp, material strata. Enough for a walkable, varied
test world. **Not biome content.**
→ *Accept:* a generated test region contains hills, caves, overhangs, and at least three
strata; cross-platform bit-identical.

**C6. Deposits**
Deposit noise stage; deterministic `DepositId`; computed voxel → deposit membership;
lazy counters in the deposit branch; `Mine` decrements.
→ *Accept:* no per-voxel deposit storage exists; mining a deposit to exhaustion stops
decrementing; counters replay identically.

**C7. Generated-default hashing**
On-demand default leaf hashes for unedited sections, cached.
→ *Accept:* an unedited chunk's root equals the root computed by explicitly generating
and hashing every section, verified on a test chunk; the on-demand path is measurably
faster than the explicit one.

**C8. Worldgen gate**
CI generates a fixed set of chunks from a fixed seed on all three platforms and compares
chunk roots. Golden roots committed with a documented regeneration procedure.
→ *Accept:* gate green and blocking; a deliberately perturbed noise function is caught
with a diagnostic naming the first divergent section.

---

## Phase D — Persistence (weeks 8–14)

**D1. Canonical encoding**
Hand-written, versioned, little-endian encoding for sections, deposit counters, edit
records, snapshots, descriptors. No serde on sim types.
→ *Accept:* encode → decode round-trips; every record carries a version; decoding an
unknown version fails cleanly rather than misreading.

**D2. `ChunkStore` and redb backend**
Trait plus redb implementation holding opaque canonical bytes.
→ *Accept:* store never interprets sim state; iteration used only by declared key order.

**D3. Delta log, snapshots, compaction**
Append-only per-chunk log; snapshots with chunk root; compaction after verified
snapshot.
→ *Accept:* load = snapshot + log replay reproduces the saved root exactly; compaction
never discards a record before its superseding snapshot is verified.

**D4. Crash safety**
Kill the process at random points during save and compaction.
→ *Accept:* every surviving save loads to a root that matches either the pre-save or the
post-save state — never a third state, never a corrupt load.

**D5. Save/load gate**
Save on one platform, load on the other two.
→ *Accept:* loaded roots identical on all three.

---

## Phase E — Meshing (weeks 6–16)

**E1. Resolution-agnostic Surface Nets**
Takes a sampled scalar field plus voxel size, not a `Section`. Material per vertex from
dominant contributing cell.
→ *Accept:* meshes a section, a synthetic sphere field at 0.1 m resolution, and a
synthetic field at 4 m resolution with the same code path.

**E2. Section meshing with borders**
One-voxel neighbour border read for seamless equal-LOD boundaries.
→ *Accept:* no cracks between adjacent sections at LOD 0 across a test region.

**E3. LOD 0–5 with skirts**
Downsampled density per level; skirts at LOD transitions.
→ *Accept:* no visible holes at LOD transitions from any camera position on the test
terrain; 1 km view distance achieved.

**E4. Remesh-on-edit**
Dirty sections from `TickOutput` remesh before the next presented frame. Mesh-dirty and
light-dirty tracked separately.
→ *Accept:* an edit is visible on the first presented frame after its applying tick,
measured; light-dirty path exists and is exercised even though it does nothing yet.

**E5. Meshing budget**
→ *Accept:* < 1 ms per section at LOD 0 single-core on the reference machine, or a
written analysis.

---

## Phase F — Client (weeks 10–22)

**F1. Bridge**
Sim thread at fixed 30 Hz; `InputCommand` channel in; `TickOutput` channel out; section
snapshots as `Arc` of canonical form.
→ *Accept:* presentation holds no mutable reference into sim storage; the sim thread
runs at 30 Hz regardless of render frame rate; a stalled render does not stall the sim.

**F2. Bevy client**
Window, camera, flat directional light, section rendering, entity interpolation between
tick snapshots.
→ *Accept:* smooth motion at 30, 60, and 144 Hz display rates with the sim at 30 Hz.

**F3. Kinematic scaffold**
Strict-`f64` swept AABB against the density field; gravity, step-up, fly mode. Marked
for replacement at M2.
→ *Accept:* player walks the test terrain, climbs steps, cannot pass through solid
voxels; under ~400 lines; player position replays identically.

**F4. Targeting and edits**
`f32` raycast against the render mesh → integer voxel coordinate → `InputCommand`.
→ *Accept:* no `f32` in any `InputCommand`; an edit targeting beyond 25 m is rejected by
the sim, not filtered by the client.

*Test the rejection by bypassing the client filter deliberately. If the client is the
only thing enforcing reach, the M7 authority has nothing to build on.*

**F5. Save/load in the client**
New world from seed, save, quit, load, continue.
→ *Accept:* root after load equals root at save; edits made after load replay
correctly.

**F6. Edit-replay gate**
CI replays a recorded client session — walking, flying, mining, placing, a `FillBox` —
on all three platforms.
→ *Accept:* per-tick world roots bit-identical; gate blocking.

---

## Phase G — UI widget layer (weeks 3–24, parallel)

**G1. Scroll container**
→ *Accept:* nested scrolling, clipping, wheel and drag.

**G2. Virtualized list and grid**
→ *Accept:* 10,000 items at ≥ 60 fps on the medium tier; only visible rows instantiated,
verified by entity count.

**G3. Text input**
Single and multi-line, cursor, selection, clipboard, IME passthrough.
→ *Accept:* works with a non-Latin IME on at least one platform.

**G4. Rich text**
Mixed styles in a run; inline icons.
→ *Accept:* renders a styled paragraph with inline icons, wrapping correctly.

**G5. Focus and navigation**
Keyboard and gamepad traversal, visible focus ring.
→ *Accept:* every M1 screen is fully operable without a mouse.

**G6. Theming**
Title-supplied style tokens; no hardcoded colours in engine widgets.
→ *Accept:* swapping the token set restyles every widget; a grep finds no colour
literals in `polytope-ui`.

**G7. M1 screens**
Debug overlay, material picker (virtualized grid), save/load menu (text input).
→ *Accept:* built entirely from G1–G6 widgets.

---

## Phase H — Hardening (weeks 24–28)

**H1. Budgets**
Measure every `SPEC.md` §15 budget on the reference and medium-tier machines.
→ *Accept:* met, or a written analysis per miss.

**H2. Long-run soak**
Nightly: generate, walk a scripted path through ≥ 25 chunks, perform 100,000 random
edits, save, load, replay, compare roots.
→ *Accept:* two weeks of nightly green.

**H3. Fuzz**
Nightly fuzz of edit sequences and canonical-form transitions.
→ *Accept:* running, filing issues with seeds on failure.

---

## Named deferrals

Carried forward explicitly, each with an owner and a due milestone:

| Deferral | Due | Why deferred |
|---|---|---|
| Seam blending for hot-inserted chunks | M7 | Needs the live chunk-insertion protocol |
| Transvoxel LOD stitching (replacing skirts) | M10 | Visual quality; skirts are acceptable until the renderer milestone |
| Dual Contouring | Review at M5 | Only if prefab and masonry sharp features look unacceptable under Surface Nets |
| Multiplayer rule for distant edited terrain | M7 | Depends on interest management |

## Parallel, not part of M1

Vivarium continues independently. Its result gates M3, not M1. If Vivarium concludes
during M1, record the outcome in `PROJECT.md` — it changes what M3 builds on.
