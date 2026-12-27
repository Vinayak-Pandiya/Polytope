# Vivarium Integration Contract

Part of the [collaborator roadmap](../ROADMAP.md). Vivarium is the sibling repository
(`../Vivarium` next to the Polytope checkout) that answers the highest-risk question in
the project: can creatures be generated from genomes and still look and move like
animals, for most random samples? Engine spec §9–§10 and §19 R8 ("Genome→animation
quality below acceptable", **Critical**). Its result **gates M3** (`.claude/PLAN.md`,
"Parallel, not part of M1"; `.claude/PROJECT.md` §1).

This file says what Polytope will take from Vivarium, where the sim/presentation line
falls, and what state Vivarium is in. It is not Vivarium's plan; that lives in
`Vivarium/.claude/PLAN.md`.

---

## 1. What Vivarium is and is not

- A standalone Bevy prototype. Its SPEC §4 non-goals: "Determinism · fixed-point · engine
  integration · schema DSL · networking · … any code intended for reuse." It explicitly
  allows floats, stock Bevy, third-party crates and hardcoding.
- So **no Vivarium code is copied into Polytope sim crates.** Vivarium's VERIFICATION §3
  "Clear pass": "M3 ports the pipeline into the engine's sim domain with fixed-point
  numerics. Budget the port separately; it is a real piece of work, not a copy."
- What carries over is **designs, data formats, measured thresholds and test methods**,
  plus presentation-side code that may be ported nearly as-is (animation is presentation;
  spec §10: "Foot placement is presentation-domain, so IK may use floats").

## 2. What Polytope consumes

| Artifact | Vivarium source | Polytope destination (M3+) | Domain |
|---|---|---|---|
| **Genome model**: per-limb genes (segment count, lengths, girth, role, attachment), mirror symmetry, declared ranges | `src/genome.rs` (`Genome`, `Limb`, `Segment`), `genomes/*.ron` (ant, bat, biped, bird, crab, eel, fish, kangaroo, mantis, quadruped, raptor) | `polytope-genome`, genes as `FxSmall` Q16.16 (PROJECT §3.10), canonical encoding, schema from the M3 DSL (spec §20.4) instead of RON | **Sim** |
| **Skeleton synthesis** (symmetry operator over limb templates) | `src/skeleton.rs` | `polytope-morphogen` skeleton stage | **Sim** (collision proxies and capabilities derive from it) |
| **Volume** (SDF/metaballs around bones) | `src/volume.rs` | `polytope-morphogen` volume stage, emitting a sampled scalar field plus a voxel size for the M1 mesher (`polytope-mesh::nets`, SPEC.md §9.3). PROJECT §3.10: "The volume stage must stay a sampled scalar field the resolution-agnostic mesher can consume." | Presentation (the mesh), unless a later kit decides otherwise |
| **Mesh extraction** | `src/mesh.rs` (an existing crate, Vivarium SPEC §5.4) | Replaced by the engine's own Surface Nets | Presentation |
| **Skinning** (bone-distance / bone-heat weights) | `src/skin.rs` | `polytope-anim`, or a presentation module of morphogen | Presentation |
| **Rig description**: limbs with `Role` (`Leg, Arm, Wing, Fin, Tail, Head, Antenna`), side, station (−1 rear … +1 front), bone chain, reach, rest direction, effector, mass, web area; spine, torso, look chain, joint limits, body length, hip height, mass, volume, wing span | `src/rig.rs` (`Rig`, `LimbRig`, `JointRig`, `Effector`) | Derived from the sim skeleton. Rig *geometry* that feeds capabilities and hitboxes is sim; using the rig for posing is presentation. | Split |
| **Generalized motion clips**: curves over normalised time for root, spine and per-role effector goals in limb-normalised space, selected by role/side/station | `src/motion/clip.rs` (`Clip`, `Curve`, `Channel`, `Select`), `assets/motions/{idle,run,turn,walk}.ron` | Clip library as content-addressed data; evaluator in `polytope-anim` | Presentation (pose only) |
| **Locomotion synthesis and IK** (shared cycle per creature, duty factor from speed, one ground query per plant, chain IK) | `src/motion/{mod.rs,chain.rs}` (the older `ik.rs`/`fabrik.rs` are deleted) | `polytope-anim` (spec §10: gait, IK, balance). **Foot IK with ground raycasts is presentation only**, the standard game technique. | Presentation. Ground rays read the sim density field through a bridge read-only view. |
| **Root dynamics**: jump, strike, swim, fly controllers; `Body` summary (mass, body length, hip height, leg reach, wing span/area, fin area, volume, undulation, spring) | `src/dynamics/{jump,strike,swim,fly}.rs`, `src/dynamics/mod.rs` | Root motion that changes where a creature *is* is **sim**: it drives the creature's **capsule character controller** (M2-PLAYER / M9) in strict `f64`. Limb poses stay presentation. | Split, see §3 |
| **Capability envelope and traits**: max step-up/down, gap span, slope, ledge, cruise/top speed, turning radius, safe fall, plus swim speed, dive depth, flight ceiling, glide ratio; named traits with thresholds | Vivarium PLAN 4b.1–4b.3, 6.4, 7.5 (analytic in `src/dynamics/*`: `max_jump`, `max_safe_drop`, `can_clear`, `swim_speed`, `flight_ceiling`, `can_fly`) | Per-creature values derived from the genome → controller parameters (**step offset = max step-up, slope limit = max slope**) → **racial abilities and disabilities** (PROJECT §3.11) → authority grants/denies (spec §7, §14) and capability-aware routing (M9) | **Sim** |
| **Hitboxes** (proposal, owner direction 2026-12-27) | Bone chain and flesh radius per bone from `rig.rs` / `volume.rs` | Per-bone capsule (or box) hitboxes generated from the skeleton and girth genes, used for combat hit detection (M6) | **Sim** (hit detection is arbitrated) |
| **Baked tables (bake once, play back + foot IK)**: each creature's walk/run/fly cycles are baked once (~190 ms) and played back with foot IK (~2.5 µs) or without it at LOD (~1.3 µs); no per-frame simulation in game | `src/motion/lod.rs` (`Baked`, `Table`, `Lod`, `Fade`), versioned encoding + disk cache in `src/bake_io.rs` | `polytope-anim` LOD, content-addressed by `hash(genome, LOD)` (spec §9) | Presentation |
| **Objective metrics and the random-sample method**: mesh validity, locomotion metrics, gene-space validity, the rejects folder | `Vivarium/.claude/VERIFICATION.md` §1, `src/motion/metrics.rs` | M3 test suites: random genomes per body plan with thresholds (≥ 90% valid meshes, ≥ 80% locomotion pass) | Test method |
| **Authored-timing rule**: wind-up/active/recovery frame counts constant across body proportions | Vivarium SPEC §6, PLAN 4.4 | Move definitions in M5/M6 combat; spec §10 | Sim (timing), presentation (pose) |

## 3. The boundary: sim vs presentation

The rule: **anything that changes the hashed world, or that another client must agree
on, is sim. Anything that only changes pixels is presentation.**

| Sim (deterministic, lint-enforced, hashed) | Presentation (floats OK, never authoritative) |
|---|---|
| Genome, flattened and canonical; its hash | Mesh, skin weights, materials, colours |
| Skeleton geometry, mass, body dimensions | Limb poses, foot IK, ground raycasts, look-at |
| Capability envelope and traits | Clip evaluation, blending, gait phase visuals |
| Capsule controller state: position, velocity, heading, stage (grounded / airborne / swimming / flying) | Secondary motion, balance lean (unless it changes the root) |
| Per-bone hitbox capsules, posed by a **sim-side** coarse pose (move phase), not by the presentation IK pose | Pose retargeting within the timing |
| Move timing (frame counts) | LOD baked tables |
| Derived ecosystem state (M9: `f(seed, tick) ⊕ event_log`) | Debug overlays |

**Game-grade fidelity, deterministic everywhere (owner direction 2026-12-27).** A
creature or player is simulated as simple proxies, a capsule controller against the voxel
field plus capsule/box hitboxes, not as a full articulated body. Small visual mismatches
between the animated mesh and the proxies (a foot a few centimetres off, a hitbox slightly
larger than the arm) are acceptable. What stays exact: the proxies themselves are sim
state and must be bit-identical on every client, because spec §2 makes determinism what
"makes disputes rare". "Tolerance" means a simpler model, never cross-platform drift.

Consequences for the port:

1. Vivarium's `f32`/`glam` dynamics (`Body`, `RootState`, jump/swim/fly controllers) are
   rewritten in strict `f64` (physics domain, spec §2) or `Fx`/`FxSmall` (genes, and
   capabilities that enter authority checks), with transcendentals from `polytope-f64` /
   `polytope-fixed`, and no `mul_add`.
2. Any random choice in creature generation uses `polytope-rng` with a purpose tag;
   Vivarium's `--random --seed N` sampler is replaced.
3. Genome files move from RON (serde) to the M3 schema DSL plus a canonical encoding
   (invariant 16).
4. Fluids: swimming needs a water notion in the voxel world. That is open question Q11
   in ROADMAP §7, to be decided before M2's collision API is frozen.
5. Ground and obstacle queries from animation go through a bridge read-only view, never
   by reaching into sim storage.

## 4. Vivarium's current state (as of 2026-12-27)

From `Vivarium/.claude/PLAN.md` and its git log. Phase 7 ("Generalized motion", owner
direction 2026-12-26) replaces the Phase 3 runtime with Spore-style motion retargeting
(Hecker et al., SIGGRAPH 2008).

| Phase | Item | State |
|---|---|---|
| 1–2 | Scaffolding, static creature | Done |
| 3–4, 4b | Original gait runtime, generalization, capabilities | Done, then superseded by Phase 7 (Phase 3 runtime deleted in the 7.1 fixes, `586029c`) |
| 6 | Aquatic and flying (genes, swimming, flight) | Folded into 7.1 (genes) and 7.4 (runtime) |
| 7.1 | Morphology v2: per-limb genes, 11 example body plans | **Done** (merges `46adca2`, `d71d1ec`, `d224d70`; mesh failures 0/8000) |
| 7.2 | Motion core: rig, clips, evaluator, IK, locomotion, blending; walk/run/turn/idle; baked playback + foot IK as default runtime | **Done** (main `735bbbc`; stepped course 42/42 walk and run within 5 cm, holds on 40 unseen seeds) |
| 7.3 | Actions: jump, strike/punch, grab, idle variations, look-at | **Done** (merge `661cad9`) |
| 7.4 | Media: swim and fly as clips on the same core | **Done** (merge `5e4a9f6`) |
| 7.5 | Geometric capability envelope + traits, routing on the new locomotion, baked LOD tables, legacy deletion | **Done** (merge `5214834`). Phase 7 accepted 2026-12-27, PASS WITH FINDINGS |
| 5 | Decision: sampling at scale (150 genomes), clip capture, blinded review panel, written decision | Not started; runs after Phase 7 |

Integration surface (main `735bbbc`): Vivarium is a library crate (`src/lib.rs`,
`vivarium::build` → creature + `Baked`), with a `Ground` trait in `src/ground.rs` and a
byte-stable bake encoding in `src/bake_io.rs`. **Blocking for Polytope integration:** the
`Ground` trait exists but nothing uses it yet; `Animator`, `Lod`, `Action`, `Media` and
`Router` still take the concrete `&Terrain` (about 15 public functions) and `route::Map`
reads arena boxes directly. Switch them to `&dyn Ground` before the bridge hooks up voxel
ground.

Open findings from the Phase 7 acceptance (game-grade, not blocking): swing shin clips the
ridge on some fast runs; swing-foot snaps over drops on big runners; land creatures swim
upright; wing tips dip through the ground on take-off/landing (worst 48 cm); wing T-pose on
spot turns; torso clips step corners on high-step routes; wide creatures advertise a 0 gap
jump; two seeds over-advertise a route they can't carry out.

Vivarium budgets that become M3 inputs: genome → posed creature < 500 ms;
skeleton+volume+mesh < 200 ms; < 15,000 triangles at full LOD; < 120 bones (Vivarium
SPEC §7); motion ≤ 50 µs per creature per frame at full detail, ≤ 5 µs at LOD (PLAN 7).

## 5. Handoff checklist (owner: W6, verified by Opus 5.6)

Before M3-KIT is written:

1. The Vivarium Phase 5 decision document is signed (pass / conditional / fail, per its
   VERIFICATION §3). On **fail**, M3 is replanned from the Vivarium VERIFICATION §4
   fallback branches; don't start M3-MORPH.
2. A short "port spec" lists, for each row of §2, what is kept (design), what is
   rewritten (numerics) and what is discarded.
3. The clip format (`Clip`, `Curve`, `Channel`, `Select`) and the `Role`/station/side
   rig vocabulary are frozen as a versioned data format.
4. The capability list and trait thresholds are frozen, with units and value ranges
   representable in `FxSmall`, and mapped onto capsule-controller parameters.
5. The hitbox generation rule (which bones get capsules, radius from girth) is written
   down and checked on the 11 example genomes.
6. Gene ranges are confirmed representable in Q16.16 (PROJECT §3.10).
7. The test genomes (`genomes/*.ron`) and the rejects folder are exported as M3 test
   fixtures, converted to the canonical format.
