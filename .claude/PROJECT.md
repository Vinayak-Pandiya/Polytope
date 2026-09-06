# PROJECT.md — Polytope

**This document is context, not scope.**

Read it to understand where the project is going. Do **not** build anything described
here that is not in the current milestone's `PLAN.md`.

Its purpose is narrow and specific: several decisions that look obviously correct for
the milestone in front of you are wrong for the project. A flat state hash is the right
call for M0 in isolation and forces a rewrite at M8. A fast PRNG is the right call for
M0 in isolation and forces every call site to change at M8. This document exists so
those choices get made once.

If something here seems to require work now, it doesn't. Raise it instead of building it.

---

## 1. Where this is going

Polytope is a base engine for multiple MMO RPG titles. The full specification is
`polytope-spec-v1.0.md`; this is the shape of it in one page.

A voxel world, chunked at 1024 m, where biology, materials, magic and permission are all
editable data rather than hardcoded content. Players connect to *networks* rather than
servers — maintained ones with enforced rules, private ones with community rules.

Clients simulate; the server orders and samples. Every client runs the full simulation
locally and submits a small commitment per window; the server verifies a sampled fraction
and adjudicates challenges by bisecting to a single disputed tick. This is why
determinism is load-bearing: not for anti-cheat, but because two clients disagreeing
about a falling tree escalates to the arbiter, and re-simulation is exactly the cost the
architecture exists to avoid.

Progression is authority, not numbers. Capabilities are grants in an IAM-style system,
and races, jobs, titles, death states and miracles all fall out of it.

The milestone arc:

| M | What it establishes |
|---|---|
| **M0** | Determinism, provable in CI. **← current** |
| M1 | Voxel world, meshing, chunk model, single-player, UI widget layer |
| M2 | Physics: Rapier fork, determinism audit, chunk entities |
| M3 | Genome pipeline in-engine; schema DSL; schema-driven editors |
| M4 | Authority system; crystal substrate; inventory |
| M5 | Spell IR and VM; artificer prefabs |
| M6 | Combat, prediction, small-scale multiplayer — **the fun gate** |
| M7 | Chunk sharding, boundary bands, transit, interest management |
| M8 | Verification tiers, aggregation tree, VDF, circuit pipeline |
| M9 | Three-tier ecosystem, full food web |
| M10 | Renderer global illumination |
| M11 | Sieges, cities, dungeons, governance |
| M12 | Content, balance, launch |

Roughly five years parallelized. **Vivarium** runs in parallel with M0, answering
whether procedural creatures are viable at all.

---

## 2. Forward constraints that bind current work

These are the reason this document exists. Each is a decision you will make in M0 or
Vivarium whose consequences land in a later milestone.

### 2.1 There are two hashes, and confusing them costs a rewrite

**State hashing** (replay comparison) and **randomness derivation** are different jobs
with different requirements. Use one hash for both and M8 rewrites every RNG call site.

| Use | Hash | Why |
|---|---|---|
| Per-tick state hash, replay comparison | **BLAKE3** | Fast, never enters a circuit |
| Randomness that may need proving — loot, craft resolution, drop tables | **Poseidon over Goldilocks** | Plonky2's native hash; BLAKE3 in-circuit is brutally expensive |
| Bulk simulation randomness — ecosystem wandering, cosmetic variation | Fast hash (splitmix64 etc.) | Never proven; verified by recomputation instead |

**Design the PRNG API so the choice is explicit and auditable.** The `purpose` tag
should carry a provability class, so a call site that may one day need a proof is
visibly distinct from one that never will. Retrofitting that distinction across a
codebase is far worse than declaring it now.

### 2.2 State hashing must be tree-shaped, not a flat stream

A flat BLAKE3 stream over all entities is the obvious M0 implementation and it works
perfectly for replay comparison. It is also useless at M8, where commitments require
proving *one entity's* inclusion without rehashing the world.

**Build the hash as a tree from the start:** entity → leaf, chunk → subtree, world →
root. Almost no extra work in M0, and it means the M0 state hash *becomes* the M8 state
Merkle root rather than being replaced by it.

At M0 there is one chunk and it is notional. Structure it anyway.

### 2.3 Entity IDs end up inside circuits

Entity IDs appear in Merkle commitments and circuit witnesses at M8. So ID assignment
must be **deterministic and reproducible from the input log alone** — never derived from
allocation order, memory address, wall clock, or a global counter that can drift.

Generation counters must also be reproducible. If two replays of the same log produce a
different generation on the same slot, the commitment differs and the replay gate fails
for a reason that will take days to find.

### 2.4 Prefer squared distances; avoid `sqrt` in provable paths

Movement-bound verification at M8 compares distance against `v_max × Δt`. Comparing
*squared* distances against `(v_max × Δt)²` gives the same answer with no square root,
and square root is meaningfully expensive to arithmetize.

Establish squared-magnitude comparison as the idiom in M0's APIs. It costs nothing now
and keeps the M8 circuit small.

### 2.5 Physics is `f64`, and M0 must prove `f64` determinism too

**This is the constraint most likely to be missed.**

M0 as originally drafted proves fixed-point determinism. But per spec v1.0 §2, the
*physics domain runs on strict IEEE `f64`* — fixed-point is only for values entering
circuits. Rapier is forked at M2 with an `f64` feature.

So if M0 only exercises fixed-point, cross-platform `f64` determinism goes untested until
M2, which is precisely the late discovery M0 exists to prevent.

**`polytope-testsim` must exist in two variants — fixed-point and strict-`f64` — and both
must pass the three-platform bit-identical replay gate.** See the M0 kit amendment.

The `f64` variant is also the rehearsal for the Rapier audit: it teaches the team what
breaks float determinism in practice (dependency `mul_add`, libm, autovectorized
reduction) on code they wrote, before they meet it in code they didn't.

### 2.6 Tick rate and window structure are fixed downstream

30 Hz sim tick is not an M0 convenience — netcode submission windows (2–5 s), VDF chain
cadence, and rollback depth are all expressed in ticks. Do not make it configurable "for
flexibility"; a configurable tick rate is a configurable protocol.

### 2.7 `polytope-sim-core`'s entity storage is scaffolding; its conventions are not

Bevy ECS is the M1 storage. M0's entity storage is a stand-in that will be replaced.

**Do not over-invest in it.** Do not build a general-purpose ECS — it will be discarded
and it will fight Bevy.

But the *conventions* around it persist: sorted-ID iteration, canonical field ordering,
tree-shaped hashing, the tick loop contract. Those carry into M1 unchanged. Invest in the
conventions, not the container.

### 2.8 Vivarium: gene values become `FxSmall`

Vivarium uses floats, correctly. But at M3 the pipeline ports into the sim domain, where
gene values are `FxSmall` — `i32` Q16.16, range ±32,768, resolution 1.5 × 10⁻⁵.

**Keep gene ranges inside what Q16.16 can represent.** No gene needing more than about
four decimal digits of precision, none spanning enormous dynamic range. A gene space that
only works in `f32` is a gene space that has to be redesigned at M3, invalidating the
prototype's result.

### 2.9 Vivarium: keep the volume stage a sampled scalar field

M3 reuses the engine's Surface Nets implementation for isosurface extraction. Vivarium
may use any extraction crate it likes, but the *volume representation* it feeds should be
a sampled scalar field that Surface Nets can consume — not a mesh-space blend or anything
exotic. Otherwise the M3 port is a rewrite of the stage most likely to have been tuned by
taste.

### 2.10 Vivarium: canonical genome serialization

M3 content-addresses generated meshes by `hash(genome, LOD)`. That requires genome
serialization to be canonical — stable key ordering, no float formatting ambiguity, no
map iteration order.

Cheap to establish now, tedious to retrofit, and it makes Vivarium's own reproducibility
guarantees stronger in the meantime.

---

## 3. Decisions that look right locally and are wrong globally

A checklist for the moment you're about to do something sensible.

| Tempting | Why not |
|---|---|
| One hash for everything | §2.1 — costs an M8 rewrite of every RNG call site |
| Flat state hash stream | §2.2 — cannot produce inclusion proofs |
| Fast RNG everywhere | §2.1 — provable rolls need a circuit-friendly hash |
| Skip the `f64` test variant | §2.5 — defers the real determinism risk to M2 |
| Configurable tick rate | §2.6 — the tick rate is protocol |
| A really good ECS in M0 | §2.7 — discarded at M1, fights Bevy |
| `sqrt` in distance comparisons | §2.4 — expensive to arithmetize |
| Global entity counter | §2.3 — not reproducible from the log |
| Fixed-point in Vivarium | Slows every iteration for zero benefit; it's a taste question |
| Engine abstractions in Vivarium | It's throwaway; abstractions cost iterations |
| Wide gene ranges in Vivarium | §2.8 — must survive the Q16.16 port |

---

## 4. Do not build these yet

Present in the specification, absent from current scope. If you are writing any of it,
stop and ask.

Voxels · meshing · rendering · Bevy integration · real physics · Rapier · real
networking · WebRTC · Plonky2 · circuits · VDF · the authority system · crystals ·
the spell VM · schema DSL · UI beyond Vivarium's debug sliders · gameplay of any kind.

M0's exit criteria are in `VERIFICATION.md` and **nothing else counts as progress.** The
milestone is deliberately small. Its value is that its guarantee is unconditional, and
scope creep is the main way that value gets lost.

---

## 5. Where to look things up

| Question | Source |
|---|---|
| What is the engine, overall | `polytope-spec-v1.0.md` |
| What am I building right now | milestone `SPEC.md` and `PLAN.md` |
| How do I work in this repo | milestone `CLAUDE.md` |
| When is it done | milestone `VERIFICATION.md` |
| Why does a later milestone need X | `polytope-spec-v1.0.md`, then this document §2 |

When the spec and a milestone document disagree, the milestone document wins for current
work and the disagreement is a bug — report it. The spec is the destination; the
milestone is the road.