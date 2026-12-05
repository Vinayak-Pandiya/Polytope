# PROJECT.md — Polytope

**This document is context, not scope.**

Read it to understand where the project is going. Do **not** build anything described
here that is not in the current milestone's `PLAN.md`.

Its purpose is narrow: several decisions that look obviously correct for the milestone
in front of you are wrong for the project. This document exists so those choices get
made once.

If something here seems to require work now, it doesn't. Raise it instead of building it.

---

## 1. Where this is going

Polytope is a base engine for multiple MMO RPG titles. The full specification is
`polytope-spec-v1.0.md`; this is the shape of it in one page.

A voxel world, chunked at 1024 m, where biology, materials, magic and permission are
editable data rather than hardcoded content. Players connect to *networks* rather than
servers — maintained ones with enforced rules, private ones with community rules.

Clients simulate; the server orders and samples. Every client runs the full simulation
locally and submits a small commitment per window; the server verifies a sampled
fraction and adjudicates challenges by bisecting to a single disputed tick. That is why
determinism is load-bearing: two clients disagreeing about a falling tree escalates to
the arbiter, and re-simulation is exactly the cost the architecture exists to avoid.

| M | What it establishes | Status |
|---|---|---|
| M0 | Determinism, provable in CI | **Complete** |
| **M1** | Voxel world, worldgen, meshing, persistence, single-player client, UI widget layer | **← current** |
| M2 | Physics: Rapier fork, determinism audit, chunk entities | |
| M3 | Genome pipeline in-engine; schema DSL; schema-driven editors | |
| M4 | Authority system; crystal substrate; inventory | |
| M5 | Spell IR and VM; artificer prefabs | |
| M6 | Combat, prediction, small-scale multiplayer — **the fun gate** | |
| M7 | Chunk sharding, boundary bands, transit, interest management | |
| M8 | Verification tiers, aggregation tree, VDF, circuit pipeline | |
| M9 | Three-tier ecosystem, full food web | |
| M10 | Renderer global illumination | |
| M11 | Sieges, cities, dungeons, governance | |
| M12 | Content, balance, launch | |

**Vivarium** runs in parallel, answering whether procedural creatures are viable. Its
result gates M3.

---

## 2. What M0 established — now load-bearing

These are no longer forward constraints; they are the foundation. Everything in M1
builds on them unchanged.

| Established | Consequence for later work |
|---|---|
| Sim crates are `no_std` (+alloc) | `f64::sin`, `HashMap`, `Instant::now`, `mul_add`, `rayon` are compile errors in sim code, not lint findings |
| Crate split: `fixed` / `field` / `rng` | `polytope-fixed` and `polytope-field` have **empty** dependency sets |
| Two derivation paths in `polytope-rng` | Purpose tag carries a provability class: **Provable** → Poseidon over Goldilocks, **Bulk** → splitmix64 |
| Tree-shaped state hash | entity → leaf, chunk → subtree, world → root; the M8 Merkle root *is* this tree |
| Strict-`f64` determinism proven | Physics and worldgen may use `f64` within the documented permitted-operation set |
| Provable rolls are power-of-two or fixed-width multiply-shift | Rejection sampling cannot be arithmetized |
| Declared `i64` ↔ field encoding | Never an implicit `as u64` |
| `Cargo.lock` committed, `--locked`, `target-cpu` pinned, `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` asserted unset | The baseline cannot be quietly unpinned |
| Turmoil wrapped, fault schedules from `polytope-rng` | Turmoil provides clock and sockets, never randomness |
| Four crate classes: sim / determinism-relevant / boundary / presentation | Every crate declares its class; the lint enforces it |

---

## 3. Forward constraints that bind M1

Decisions you will make in M1 whose consequences land later. Each is written into M1's
`SPEC.md`; this is why.

### 3.1 Sim state does not live in Bevy's ECS — *amends the earlier §2.7*

An earlier version of this document said Bevy ECS would be M1's storage. That was wrong.
Bevy queries iterate in storage order, its scheduler runs systems in parallel, it
requires `std`, and it changes across releases. Every one of those breaks an M0
invariant, and the last would make every Bevy upgrade a determinism audit for ten years.

**The sim world lives in `polytope-sim-core`'s own storage. Bevy is the presentation
host.** `polytope-bridge` is the single crossing point.

### 3.2 Collision derives from the voxel field — for M2

Rapier at M2 will build collision from voxel data. It must be the **sim-domain density
field**, never the render mesh — the mesh is `f32`, LOD-dependent, and non-authoritative.
This is why density is sim state in M1 and why no sim crate may depend on
`polytope-mesh`.

### 3.3 The mesher is resolution-agnostic — for M3 and M5

The same Surface Nets code meshes creature scalar fields at M3 (Vivarium's volume stage,
ported) and artificer prefabs at arbitrary resolution at M5. It must take a sampled
scalar field and a voxel size, not a `Section`.

### 3.4 Voxel state joins the M0 tree — for M7 and M8

Section leaves and deposit leaves live in the chunk subtree. At M7 a chunk authority
sequences edits against exactly this subtree; at M8 an inclusion path proves one
section's content against a committed root. M1 must demonstrate the inclusion path.

### 3.5 Worldgen is a function of the descriptor — for M7

Chunks are hot-insertable (spec v1.0 §3). If worldgen were `f(coordinates)`, inserting a
chunk would change the terrain of its neighbours. Worldgen is `f(descriptor,
section_index)` with an immutable descriptor, and the descriptor reserves a
blend-profile field so M7 can smooth seams around inserted chunks.

### 3.6 Edits carry coordinates, and the sim enforces reach — for M7

At M7 the chunk authority validates every edit. It can only do that if edits arrive as
integer coordinates and the validation logic already lives in the sim. M1's client may
filter out-of-reach targets for UX, but the sim must reject them independently.

### 3.7 Mesh and lighting schedules stay separate — for M10

M1's lighting is flat, but the mesh-dirty and light-dirty paths must already be
independent. M10's probe grid plugs into the light path; if M1 merges them, M10 has to
untangle them first.

### 3.8 Deposits are per-deposit, computed, never per-voxel — for M4 and M9

M4 attaches crystal yields to deposit depletion; M9's ecosystem and economy tuning read
deposit geography. A per-voxel deposit field would be the per-instance memory blowup
the spec forbids.

### 3.9 Canonical encoding, never derived serialization — for M7 and M8

Anything hashed or persisted as sim state is hand-encoded and versioned. At M7 these
bytes cross the network between authorities; at M8 they are committed. A serde upgrade
that changes byte layout would silently fork every world.

### 3.10 Vivarium carries-over, unchanged

Gene values will be `FxSmall` (Q16.16) at M3 — keep gene ranges representable. The
volume stage must stay a sampled scalar field the resolution-agnostic mesher can consume.
Genome serialization must be canonical for M3's content addressing.

### 3.11 Aquatic and flying organisms, and capability traits — owner direction 2026-12-05

The same engine will generate underwater and flying organisms, not only walkers
(Vivarium PLAN phase 6). Engine consequences to keep open now, none built in M1:
- the voxel world needs a fluid notion (a water material and per-voxel or per-region
  water presence that the sim can query) — do not assume "air or solid" is the whole
  material model; materials stay a table (MaterialId), never a boolean;
- collision from the voxel field (3.2) must serve swimmers and flyers, not just
  ground contact; the M2 kinematic scaffold must not bake in "always on the ground";
- creature capabilities (max step, gap span, slope, swim depth, flight ceiling) are
  explicit per-creature values derived from the genome and become racial abilities
  and disabilities; navigation is capability-aware routing, not one path for all.

---

## 4. Decisions that look right locally and are wrong globally

| Tempting | Why not |
|---|---|
| Store the world in Bevy ECS | §3.1 — every Bevy upgrade becomes a determinism audit |
| Use a popular noise crate | Worldgen is consensus; most crates use `f32`, SIMD reassociation, or `mul_add` |
| Hash the section's bytes | Palette order depends on write history; hash canonical form |
| Store generated sections | Inflates saves; breaks procedural-base + delta |
| Worldgen from chunk coordinates | §3.5 — hot insertion changes neighbours' terrain |
| Build collision from the render mesh | §3.2 — mesh is `f32` and LOD-dependent |
| Put the camera ray in the input log | §3.6 — the input log is integer sim input |
| Let the client enforce reach | §3.6 — the M7 authority needs sim-side validation |
| serde for saves | §3.9 — derive output can change across versions |
| Merge mesh and light dirty tracking | §3.7 — M10 has to untangle it |
| Mesher that takes a `Section` | §3.3 — M3 and M5 need arbitrary fields and resolutions |
| Grow the kinematic scaffold into physics | Replaced wholesale at M2 |
| Call 32 m units "chunks" | "Chunk" is 1024 m; the 32 m unit is a section |

---

## 5. Do not build these yet

Physics · Rapier · creatures and genomes in-engine · crystals · inventory · the
authority system · prefabs · the spell VM · combat · networking · multiplayer · chunk
authorities · Plonky2 · circuits · VDF · ecosystem · global illumination · probes ·
biome content · node-graph editors · the schema DSL.

M1's exit criteria are in its `VERIFICATION.md`. Nothing else counts as progress.

---

## 6. Where to look things up

| Question | Source |
|---|---|
| What is the engine, overall | `polytope-spec-v1.0.md` |
| What am I building right now | M1 `SPEC.md` and `PLAN.md` |
| How do I work in this repo | M1 `CLAUDE.md`, plus M0 `CLAUDE.md` for sim crates |
| When is it done | M1 `VERIFICATION.md` |
| Why does a later milestone need X | `polytope-spec-v1.0.md`, then this document §3 |
| What did M0 settle | This document §2 |

When the spec and a milestone document disagree, the milestone document wins for current
work and the disagreement is a bug — report it. The spec is the destination; the
milestone is the road.
