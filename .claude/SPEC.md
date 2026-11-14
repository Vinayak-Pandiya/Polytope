# Polytope M1 — Voxel World

**Specification and problem statement.** Derived from engine spec v1.0 §3–§5, §16–§18,
and the M0 foundation as shipped.

---

## 1. Problem statement

M0 proved that Polytope can compute the same thing on every platform. M1 gives it
something worth computing: a world.

The world is the largest body of consensus state the engine will ever hold. Every
voxel a player mines, every deposit they deplete, every section of generated terrain is
state that two clients must agree on bit for bit, that a chunk authority will sequence
at M7, and that a Merkle commitment will cover at M8. Collision at M2 derives from it.
Prefabs at M5 are built from it. Creatures at M3 are meshed by the same extractor.

So M1 is not "make a voxel game." It is: **build a voxel world whose state is
deterministic, canonically hashed, persistent, and replayable — and put a playable
single-player client on top of it without letting the client contaminate the state.**

Three things make this hard, and they are the reasons this specification is long:

1. **Worldgen is consensus.** No client ever downloads terrain. Every client regenerates
   it from the seed, so worldgen noise must be bit-identical across platforms. Most noise
   crates do not guarantee this.
2. **Compression is not canonical.** A palette-compressed section's byte layout depends
   on the order voxels were written. Hash the bytes and two identical worlds disagree.
3. **The presentation stack wants to own everything.** Bevy's ECS, scheduler, and
   asset systems are the natural home for world state, and every one of them violates an
   M0 invariant. The boundary has to be designed, not discovered.

## 2. Scope

| Area | Deliverable |
|---|---|
| Voxel model | Sparse, palette-compressed, canonically hashed voxel storage in the sim domain |
| Worldgen framework | Deterministic noise, density pipeline, chunk descriptors, deposits — hooks, not content |
| Edits | Deterministic edit operations through the input log |
| Meshing | Surface Nets extraction with LOD, in the presentation domain |
| Persistence | Seed + delta log + snapshots; canonical encoding; save/load round trip |
| Client | Single-player Bevy application hosting the sim on its own thread |
| Player scaffolding | Kinematic controller and edit targeting — replaced by physics at M2 |
| UI | Bevy UI widget-layer foundation |
| Gates | Cross-platform worldgen and edit-replay determinism |

## 3. Non-goals

Physics and Rapier (M2) · creatures and genomes (M3) · crystals, inventory, authority
(M4) · prefabs (M5) · combat, multiplayer, networking (M6+) · chunk authorities (M7) ·
proofs, circuits (M8) · ecosystem (M9) · global illumination, probes, shadows beyond a
single directional light (M10) · biome *content* · any gameplay loop beyond mine, place,
walk, fly, save.

The kinematic player controller is scaffolding. It exists so the world can be walked
and edited before M2. Do not grow it into a physics system.

## 4. Vocabulary

"Chunk" already means the 1024 m shard (spec v1.0 §3). The meshing unit needs a
different word, or every conversation from here to launch is ambiguous.

| Term | Size | Voxels | Role |
|---|---|---|---|
| **Voxel** | 1 m | 1 | Material + density |
| **Section** | 32 m | 32³ = 32,768 | Storage, compression, meshing, hashing unit |
| **Chunk** | 1024 m | 32³ sections | Shard, consistency domain, authority unit |
| **Region** | Presentation-only | varies | LOD grouping for distant rendering |

Use these words exactly. "Chunk" never means 32 m in code, docs, or commit messages.

## 5. World extent

Chunks are **cubic: 1024 m × 1024 m × 1024 m**, 32 × 32 × 32 sections. Vertical range
is **−512 m to +512 m** relative to the datum.

A chunk is therefore 32,768 sections, but the overwhelming majority are uniform — solid
rock or empty air — and store as a single palette entry (§6.2). A generated chunk's
memory footprint is dominated by the few hundred sections that intersect the surface.

Horizontal extent is set by the chunk adjacency graph (spec v1.0 §3), not by this
milestone. Vertical adjacency is fixed: chunks do not stack. The −512 / +512 bound is
the world.

## 6. Voxel model

### 6.1 The voxel

```rust
#[repr(C)]
struct Voxel {
    material: MaterialId, // u16, index into the world's material table
    density:  u8,         // 0 = empty, 255 = solid; surface at 128
}
```

**Density is sim state, not a rendering hint.** At M2, collision derives from the voxel
field, and collision must be deterministic. If density lived only in the presentation
domain, collision would have to derive from binary occupancy while rendering showed a
smooth surface — and a player would stand on air or sink into a slope. One field feeds
both.

Material `0` is reserved for empty. A voxel with material `0` has density `0`; the
validator enforces this.

### 6.2 Section storage

- **Uniform section:** one voxel value, no index array. The common case by far.
- **Paletted section:** palette of distinct voxel values plus a bit-packed index array,
  bits per index = ⌈log₂(palette length)⌉, minimum 1.
- **Dense fallback:** raw array when the palette would exceed 4,096 entries (it never
  should in practice; the fallback exists so the code has no failure path).

Transitions between representations happen on write and are deterministic.

### 6.3 Canonical form — the hashing rule

Palette compression is not canonical. Two sections with identical voxels can have
different palettes, in different orders, depending on write history. **Hashing encoded
bytes would make identical worlds disagree.**

Canonical form is defined as:

1. Palette entries ordered by **first occurrence in a fixed scan order** — x fastest,
   then z, then y (matching the meshing traversal).
2. Unused palette entries removed.
3. Minimum bit width for the palette length.
4. Uniform sections always encoded as uniform, never as a one-entry palette.

A section is canonicalized **before hashing and before serialization**, never lazily on
read. Canonicalization is cached with a dirty flag so an unchanged section is never
re-canonicalized.

### 6.4 Hashing — joining the M0 tree

M0's state hash is a tree: entity → leaf, chunk → subtree, world → root. M1 extends
the chunk subtree:

```
world root
└── chunk subtree
    ├── entity branch        (M0, unchanged)
    ├── voxel branch
    │   └── section leaves   hash(canonical section encoding), sparse Merkle over section index
    └── deposit branch
        └── deposit leaves   hash(deposit id, remaining counter)
```

- Section index is a fixed 15-bit key (5 bits per axis), so the voxel branch is a
  **sparse Merkle tree of fixed depth 15**. Absent sections hash as the canonical
  *generated* value, not as a sentinel — see §6.5.
- Section leaf hashes are BLAKE3 (state hashing, per PROJECT §2.1). Never Poseidon here.
- Dirty sections recompute their leaf and the path to the root; untouched sections are
  never rehashed.

**An inclusion path for a single section must verify against the world root.** That is
the M8 property, and M1 must demonstrate it for voxels as M0 did for entities.

### 6.5 Generated vs. edited state

A section's content is `worldgen(descriptor, section_index)` until the first edit, after
which it is stored. Two consequences:

- **An unedited section need not be stored or hashed individually.** Its leaf hash is a
  pure function of the descriptor and index, so it can be derived. The sparse Merkle
  tree treats "never edited" as "equal to its generated value," and the default hash at
  each position is the generated section's hash.
- **This is the procedural-base + delta design from spec v1.0 §3**, applied at section
  granularity. A world that has been walked but never edited has an empty delta log.

Computing default hashes for 32,768 sections per chunk up front is too slow. Default
hashes are computed **on demand** and cached; M1's gates exercise this path.

## 7. Worldgen framework

### 7.1 Worldgen is consensus

Every client regenerates terrain from the seed. If two clients generate a different
voxel at the same position, they disagree about collision, about what was mined, and
about the chunk root. **Worldgen output is sim state and follows M0's rules without
exception.**

Most Rust noise crates are unsuitable: they use `f32`, SIMD paths that reassociate, or
`mul_add`. The engine implements its own noise.

### 7.2 Noise

- **OpenSimplex2 (2D and 3D)**, implemented in-house in `polytope-worldgen`.
- **Strict `f64`** per M0 SPEC §4.5. Simplex noise needs only add, subtract, multiply,
  and table lookup — no transcendentals — so it sits entirely inside the proven-safe `f64`
  operation set.
- Gradient selection via `polytope-rng`'s **Bulk** path. Worldgen randomness is never
  proven in-circuit; it is verified by recomputation.
- Fractal composition (fBm, ridged, domain warp) with **fixed octave counts**, declared
  per noise stack. No adaptive octaves.
- Quantization to `u8` density and `MaterialId` happens at a single declared boundary
  per stack, with round-half-to-even. Ties are rare and must still be exact.

### 7.3 Periodic noise — the wrap-around consequence

Spec v1.0 §3 makes the world wrap: opposing edges neighbour each other. Ordinary noise
is not periodic, so the terrain would tear at the wrap seam.

**Noise is sampled periodically in the horizontal axes, with period equal to the
world's initial horizontal extent.** OpenSimplex2 on a torus via 4D embedding is the
standard technique; a lattice-periodic variant is an acceptable alternative if faster.
The vertical axis is not periodic.

### 7.4 Chunk descriptors

Chunks have stable IDs and mutable coordinates, and can be hot-inserted (spec v1.0 §3).
Worldgen therefore cannot be a function of chunk coordinates alone — insertion would
change the terrain of every chunk whose coordinate shifted.

```rust
struct ChunkDescriptor {
    id:          ChunkId,
    gen_origin:  [i64; 3],   // noise-space origin, fixed at chunk creation, never changes
    gen_seed:    u64,
    stack:       StackId,     // which worldgen stack generates this chunk
    params:      StackParams, // title-defined biome parameters, opaque to the engine
}
```

**Worldgen is `f(descriptor, section_index)`.** The descriptor is immutable once a chunk
exists. Moving a chunk in the adjacency graph changes where it is, never what it is.

**Seam continuity** holds between chunks whose `gen_origin` values are contiguous in
noise space — which is every chunk created with the initial world. A hot-inserted chunk
breaks continuity with its neighbours; blending across that seam is **deferred to M7**
as a named deferral, owned by the M7 lead. M1 must not preclude it: descriptors carry a
reserved field for a blend profile.

### 7.5 The density pipeline

The engine provides a pipeline, titles provide stages:

```
descriptor → [stage 0: base density] → [stage 1..N: modifiers] → quantize → section
```

A stage is a pure function `(world_pos, previous_density, params) → density`. The
engine ships reference stages — heightfield, 3D caves, overhang warp, material strata —
enough to exercise the pipeline and produce a walkable test world. **Biome content is
title scope.** The engine's job is that any stage a title writes is deterministic by
construction, which means stages live in sim crates and inherit the lint.

### 7.6 Deposits

Per-deposit depletion (spec v1.0 §12, Q35). A deposit is a contiguous region of one ore
material, placed by a deposit noise stage.

- **Deposit identity is deterministic:** `DepositId = hash(chunk_id, deposit_ordinal)`
  where the ordinal comes from a fixed scan order over deposit seeds within the chunk.
- **Voxel → deposit membership is computed, not stored.** The deposit stage can answer
  "which deposit, if any, contains this position" from the descriptor alone. No
  per-voxel deposit field — that is exactly the per-instance memory blowup the spec
  forbids.
- **Remaining capacity is sim state**, in the deposit branch of the chunk tree (§6.4),
  created lazily on first mine.
- M1 decrements counters on mining. What mining *yields* (crystals) is M4.

### 7.7 Generation cost

Chunks and sections generate **lazily**, on demand, never whole-chunk up front. A
section is generated when first needed for simulation, meshing, or hashing.

## 8. Edits

### 8.1 Edits are inputs

A voxel edit enters the sim **only through the input log**, as a declared operation.
Replay therefore covers edits automatically, and M0's replay gate extends to the world
with no new mechanism.

| Operation | Payload |
|---|---|
| `SetVoxel` | position, voxel |
| `Mine` | position — sim resolves material, density, and deposit |
| `Place` | position, material |
| `FillBox` | min, max, voxel — bounded by a declared maximum volume |

### 8.2 Targeting is presentation; validation is sim

The client raycasts against the render mesh to decide *what the player is pointing at*.
That raycast is presentation — `f32`, non-authoritative, fine.

**The input carries the resolved voxel coordinate, not the ray.** The sim then validates:
the position is within the 25 m interaction cap (spec v1.0 §3), the voxel exists and is
editable, and the operation is permitted. A client that sends an out-of-reach coordinate
gets a rejected op, deterministically — which is exactly the behaviour a chunk authority
will need at M7.

Never put camera rays or `f32` into the input log. The input log is sim input.

### 8.3 Edit determinism

- Edits within a tick apply in input-log order.
- `FillBox` iterates in the fixed scan order from §6.3.
- An edit to an unedited section first materializes the generated section, then applies.
- Rejected edits produce a deterministic rejection record in the tick's output, so
  replay can confirm the same edits were rejected.

## 9. Meshing

### 9.1 Presentation domain

Meshing reads sim state and produces render geometry. It is `f32`, may use SIMD, may be
parallel, and is **never authoritative**. A meshing bug is a visual bug, never a desync.

**Collision never derives from the render mesh.** At M2 it derives from the voxel field
in the sim domain. Write this into the mesher's docs so nobody takes the shortcut.

### 9.2 Surface Nets

- Naive Surface Nets over the density field, surface at 128.
- **Dual Contouring is deferred.** Surface Nets is simpler and more robust; revisit only
  if sharp features (placed blocks, masonry) look unacceptably soft in review.
- Material assignment per vertex from the dominant material of the contributing cell.
- A one-voxel border from neighbouring sections is read so section boundaries are
  seamless at equal LOD.

### 9.3 Resolution-agnostic by requirement

The same extractor will mesh artificer prefabs at arbitrary resolution (M5) and creature
scalar fields (M3, reusing Vivarium's volume stage). **The mesher takes a sampled scalar
field and a voxel size, not a `Section`.** Section meshing is one caller of it.

### 9.4 LOD

The simulation bubble is 64 m; view distance is not. Distant terrain renders from
coarser meshes.

- LOD levels 0–5: voxel size 1, 2, 4, 8, 16, 32 m.
- Coarse levels mesh a downsampled density field. Downsampling is presentation and need
  not be deterministic.
- **Seams between LOD levels** use skirts in M1. Transvoxel-style stitching is a known
  better answer and a named deferral to M10.
- Target view distance: 1 km at LOD 5 on the medium hardware tier.

Distant terrain reflects player edits wherever the edited sections are loaded. In single
player that is always; the multiplayer rule is M7's problem.

### 9.5 Remesh schedule

Spec v1.0 §5: mesh rebuild is synchronous on voxel change. In M1's architecture, "the
same frame" means **the first presentation frame after the sim tick that applied the
edit**. The client must not batch or defer section remeshing past that frame. Lighting
has its own schedule (flat in M1, probes at M10) and must stay decoupled — keep the
mesh-dirty and light-dirty paths separate even though the light path does nothing yet.

## 10. Persistence

### 10.1 Model

World save = `seed + chunk descriptors + delta log + periodic snapshots`.

- **Delta log:** append-only, per chunk, one record per applied edit, canonically encoded.
- **Snapshot:** canonical encoding of every stored (edited) section and every deposit
  counter in a chunk, plus the chunk root at that tick.
- **Compaction:** a snapshot supersedes the log records before it; old records are
  discarded after the snapshot is verified.

Load = latest snapshot + replay of subsequent log records. **The loaded chunk root must
equal the saved chunk root.** That is the persistence gate.

### 10.2 Encoding

Canonical and hand-specified. No serde-derived formats for anything hashed or persisted
as sim state — derive output can change across crate versions. Little-endian integers,
length-prefixed sequences, the canonical section form from §6.3. Every persisted
record carries a format version.

### 10.3 Storage engine

A `ChunkStore` trait in `polytope-store`, with one M1 implementation over **`redb`**
(pure Rust, embedded, ACID, no C++ toolchain). The store holds opaque canonical bytes; it
never interprets sim state, so its internals do not affect determinism.

The trait exists so server-side persistence at M7 can use a different backend without
touching sim code.

## 11. Client architecture

### 11.1 The decision: sim state does not live in Bevy's ECS

Bevy's ECS is tempting as the world store. It is ruled out for sim state because:

| Bevy behaviour | M0 invariant violated |
|---|---|
| Query iteration in archetype/storage order | #7 — sorted-ID iteration |
| Parallel system scheduling | #5 — ordered reduction |
| Requires `std` | the `no_std` sim crates |
| Changes across releases | every Bevy upgrade would become a determinism audit |

So: **the sim world lives in `polytope-sim-core`'s own storage, and Bevy is the
presentation host.** Bevy upgrades then never touch determinism, which alone justifies
the split over a ten-year horizon.

This amends PROJECT.md §2.7, which anticipated Bevy ECS as M1 storage.

### 11.2 Threading

```
┌─ sim thread ──────────────────┐        ┌─ main thread (Bevy) ──────────────┐
│ fixed 30 Hz                    │ input  │ input capture → InputCommand       │
│ consume InputCommand per tick  │◄───────│ targeting raycast (f32)            │
│ apply edits, advance world     │        │                                    │
│ emit TickOutput:               │ output │ consume TickOutput                 │
│   dirty section list           │───────►│   remesh dirty sections            │
│   entity snapshot              │        │   interpolate entity transforms    │
│   rejections, tick root        │        │ render, UI                         │
└────────────────────────────────┘        └────────────────────────────────────┘
```

- **One bridge crate** (`polytope-bridge`) owns the channels and the sim thread. It is
  the only crate depending on both sim and presentation crates, and the layering lint
  names it as the single permitted crossing point.
- Sim → presentation is one-way. Presentation never writes sim state except by
  submitting `InputCommand`s.
- Section data crosses the boundary as immutable shared snapshots (`Arc`) of canonical
  sections, so meshing threads never block the sim.
- Entity transforms interpolate between the last two tick snapshots; rendering runs at
  any rate.

### 11.3 Pinning Bevy

Pin an exact Bevy version at M1 start. Upgrades are deliberate and — because of §11.1 —
presentation-only. Record the chosen version in the repo README.

## 12. Player scaffolding

Walking and flying the world before physics exists.

- **Kinematic controller in the sim domain**, strict `f64`, swept AABB against the voxel
  density field. Gravity, step-up, fly mode. No rigid-body dynamics.
- Player position is sim state and hashed.
- Lives in `polytope-sim-core` behind a module clearly marked as **replaced at M2**.

Strict `f64` rather than `Fx` because M2's physics is `f64`; the scaffold should live in
the domain its replacement will.

## 13. UI widget layer

Spec v1.0 §17: Bevy UI only, and the widget layer is months of engine work, not weeks.
M1 builds the foundation that M3's schema-driven editors stand on.

| Widget | Requirement |
|---|---|
| Scroll container | Nested, wheel and drag, clipping, momentum optional |
| Virtualized list and grid | Only visible rows instantiated; 10,000 items at 60 fps |
| Text input | Single and multi-line, cursor, selection, clipboard, IME passthrough |
| Rich text | Mixed styles within a run, inline icons |
| Focus and navigation | Keyboard and gamepad traversal, visible focus |
| Theming | Title-supplied style tokens; no hardcoded colours in engine widgets |

M1 needs only enough in-game UI to exercise these: a debug overlay, a material picker
(virtualized grid), a save/load menu (text input). **No node-graph editor yet** — that is
M3 — but the widget API must not preclude one: widgets compose, and layout is data.

## 14. Crates

New in M1, with their class (M0 established sim / determinism-relevant / presentation):

| Crate | Class | Contents |
|---|---|---|
| `polytope-voxel` | sim, `no_std` + alloc | Voxel, section storage, canonical form, section hashing, edit application |
| `polytope-worldgen` | sim, `no_std` + alloc | Noise, density pipeline, descriptors, deposits, reference stages |
| `polytope-store` | determinism-relevant, std | Canonical encoding, `ChunkStore` trait, redb backend |
| `polytope-mesh` | presentation | Surface Nets, LOD, skirts |
| `polytope-ui` | presentation | Widget layer |
| `polytope-bridge` | boundary | Sim thread, channels, snapshots — the only sim/presentation crossing |
| `polytope-client` | presentation | Bevy application |

`polytope-sim-core` gains the chunk subtree extensions and the kinematic scaffold.

## 15. Budgets

| Metric | Target | Tier |
|---|---|---|
| Generate one surface-intersecting section | < 2 ms | single core, reference machine |
| Mesh one section, LOD 0 | < 1 ms | single core |
| Edit → visible remesh | First presentation frame after the applying tick | — |
| Sim tick, player walking + 1 edit | < 5 ms | reference machine |
| Rehash after single-voxel edit | < 0.2 ms | path to root only |
| Memory, fully loaded bubble + LOD view | < 1.5 GB | medium tier |
| Frame rate, 1 km view distance | ≥ 60 fps | medium tier |
| Cold start to walkable | < 10 s | medium tier, SSD |

Measured, not designed for. Badly missed budgets trigger review, not heroics.
