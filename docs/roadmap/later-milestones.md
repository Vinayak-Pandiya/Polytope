# M2–M12 — Work Packages

Part of the [collaborator roadmap](../ROADMAP.md). The milestone list, names and
estimates come from spec §18 of the
[engine spec](../../.claude/polytope-spec-v1.0.md). Section numbers below are spec
sections.

**Read first.** None of these milestones is open. `.claude/PROJECT.md` §5: "Do not build
these yet". Each milestone starts with a **kit package** (`Mn-KIT`): an Opus 5.6-led
design pass that writes that milestone's `SPEC.md`, `PLAN.md`, `VERIFICATION.md` and
`CLAUDE.md` additions, the way M1's were derived from spec §3–§5, §16–§18. Until a kit is
approved, the packages below are **planning-grade**. They name the goal, the spec
sections, the dependencies, the crates, the key steps and pitfalls, and the acceptance
the spec implies. The kit turns them into numbered tasks with exact acceptance lines.
Anything not stated in the spec is marked **proposal**.

General rules for every later milestone:

- New sim crates are `no_std` + alloc, class **sim**, added to `CRATE_CLASSES` and, if
  they need `f64`, a `POLICY_OVERRIDES` entry for exactly the directory that needs it.
- Every new piece of hashed or persisted state joins the M0/M1 tree (entity, voxel,
  deposit branches, plus new branches) with a canonical, versioned encoding and a
  cross-platform gate.
- Every new kind of player action enters as an integer `InputCommand` and is validated
  in the sim (PROJECT §3.6).
- Presentation (animation, rendering, UI) may use floats and parallelism and is never
  authoritative.

---

## Owner direction: proven game techniques first (2026-12-27)

Applies to M2 (physics), M3/M9 (creatures) and M6 (combat).

- **Use the techniques shipped games use, and innovate where it adds value.** Players
  and creatures are not simulated as accurate articulated bodies. They are **collision
  proxies**:
  - a **capsule character controller** against the voxel density field, with a **step
    offset** (auto step-up height) and a **slope limit**, plus ground snapping and
    sliding along walls (the kinematic character controller pattern, also in Rapier's
    `KinematicCharacterController`);
  - **per-bone capsule or box hitboxes** for combat hit detection;
  - **foot IK with ground raycasts** in animation, as **presentation only**.
- **Game-grade tolerances.** Small visual mismatches are acceptable: a foot slightly
  off the ground, a hitbox a little larger than the arm, smoothing over a 1-voxel bump.
  Large ones are bugs: visibly sinking into terrain, passing through walls, hits that
  obviously missed.
- **What tolerance does not mean.** It never means cross-platform disagreement. The
  proxies are sim state, so every client computes them bit-identically and the gates
  keep zero tolerance (`.claude/CLAUDE.md`, "The gates"; spec §2: determinism "is what
  makes disputes *rare*"). Sim collision still derives from the voxel field, never the
  render mesh (invariant 12). The simplification is in the *model*, not in determinism.
- **The visible "sinking" in the M1 client** is the motivating example. M1 ticket
  H-SINK (in `m1-remaining.md`) aligns the scaffold's proxy with the rendered surface
  now; M2-PLAYER replaces the scaffold with the capsule controller.

## M2 — Physics: Rapier fork, determinism audit, chunk entities (8–12 mo)

Spec: §2 (physics `f64`, strict IEEE), §4 ("Rapier fork, `f64` feature,
determinism-audited: pinned toolchain, nondeterministic iteration stripped,
transcendentals replaced, broadphase ordering fixed, bit-identical replay test";
"Chunk-entity promotion"), §19 R15. PROJECT §3.2, §3.11. Owner direction above.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M2-KIT | M2 kit. Decide where the fork lives (vendored crate vs git submodule), the collision representation from the density field, the scaffold replacement plan, and the fluid question (ROADMAP Q11) | M1 sign-off | docs | Opus 5.6 + engine lead |
| M2-AUDIT | Size and run the Rapier determinism audit | M2-KIT | `polytope-physics` (sim; strict-f64 policy) | 2 people, Opus 5.6 |
| M2-COLLIDE | Collision from the voxel density field | M2-AUDIT | `polytope-physics`, reads `polytope-voxel` | 1–2, Sonnet 5.6 |
| M2-PLAYER | Replace the kinematic scaffold with a **capsule character controller** (step offset, slope limit, ground snap, wall slide, swim/fly modes) | M2-COLLIDE | `polytope-sim-core/src/player/` deleted, replacement in physics | 1–2, Opus 5.6 senior + Sonnet 5.6 |
| M2-HITBOX | Capsule/box hitbox primitives and deterministic overlap/sweep queries (consumed by M3 creatures and M6 combat) | M2-AUDIT | `polytope-physics` | 1, Sonnet 5.6 |
| M2-ENTITY | Chunk-entity promotion: voxel group → rigid body with a convex-decomposition collider | M2-COLLIDE | `polytope-physics`, `polytope-voxel` | 2, Opus 5.6 for decomposition determinism |
| M2-GATE | Physics replay gate on three platforms | M2-AUDIT | `polytope-worldtool`, `xtask`, CI | 1, Opus 5.6 |

**M2-AUDIT steps.** (1) Fork Rapier at a pinned version with the `f64` feature into the
workspace and give it a class. It is sim, so the full lint applies; expect hundreds of
findings and burn them down, never `allow`. (2) Strip `HashMap` iteration and
storage-order iteration; sort by stable handle/ID. (3) Replace every transcendental with
`polytope-f64`. (4) Fix broadphase pair ordering (sort pairs). (5) Remove or serialise
any parallel solver path (deterministic partition, fixed merge order, spec §2). (6) Run
the transitive `mul_add`/libm audit on the fork's closure (nalgebra, parry, simba). (7) A
bit-identical replay test of a stacking/collision scene, using the M0 testsim harness
shape. Spec §19 R15 mitigation: "Strict-`f64`; audit, don't rewrite."

**M2-COLLIDE steps.** Build colliders per section from the sim density field (heightfield
or voxel-shape collider at the 128 isosurface, or a deterministic SDF query), never from
`polytope-mesh` (invariant 12; VERIFICATION.md §1.7 "Collision independence" stays a
static check). Rebuild the collider of a dirty section in the tick that applies the
edit, in sorted section order. **PROJECT §3.11**: collision must serve swimmers and
flyers, so expose "solid / fluid / empty at point" and swept queries, not only ground
contact.

**M2-PLAYER steps.** (1) Capsule (radius, half-height) from the character's body
dimensions; for creatures, from the genome (M3). (2) Each tick, a deterministic swept
capsule move against the section colliders: move, collide, slide along the contact plane,
up to a fixed iteration count (e.g. 4), in strict `f64`. (3) Step offset: if the
horizontal move is blocked and a probe raised by `step_offset` is free, step up; for
creatures `step_offset` = capability "max step-up" (vivarium-contract §2). (4) Slope
limit: contacts steeper than `slope_limit` count as walls; ground snapping keeps the
capsule on downhill slopes within `snap_distance`. (5) Modes: walk, fly, and swim (if Q11
is approved, buoyancy as a simple vertical force in fluid voxels). (6) The capsule's
bottom rests on the **density isosurface at 128** (the same surface the mesher draws,
SPEC.md §6.1, §9.2), so the rendered feet and the proxy agree. That is the fix for
sinking. (7) Delete the M1 scaffold and its strict-f64 policy override in the same merge.
Acceptance: walks every C5 feature (hills, caves, overhangs, steps up to the offset),
never sinks more than a small tolerance (proposal: 5 cm) below the rendered surface,
never passes through solid voxels, and replays bit-identically on three platforms.

**M2-ENTITY.** A player-designated voxel group is removed from the voxel branch and
becomes an entity in the entity branch with a body, a transform in `f64` and its own
voxel payload (canonical form). The convex decomposition must be deterministic (fixed
algorithm and iteration order, strict f64) because collider shape affects sim. Structural
failure is at prefab sockets (M5), not here.

**Pitfalls.** Rapier's `parallel` feature; `HashMap` in islands; SIMD feature flags
(`simd-stable`) that reassociate; contact ordering; sleeping thresholds compared on
unordered sets. Toolchain bumps during M2 are a determinism event (README "Toolchain
upgrades").

**Acceptance (from spec §4 and §18).** Physics replay bit-identical on three platforms
(gate, blocking); a player walks, swims (if Q11 is approved) and flies through physics;
the scaffold is deleted; chunk-entity promotion round-trips through save/load with
identical roots; collision never reads the render mesh (lint).

**Parallel**: M2-AUDIT and M2-KIT's fluid decision can start as a spike at M1 sign-off.
M3's schema DSL (M3-DSL) can run in parallel with all of M2.

---

## M3 — Genome → mesh → gait, 3 body plans; schema DSL; schema-driven editors (8 mo)

Spec: §9 (biodiversity), §10 (procedural animation), §17 (editors), §20 (schema and
circuit pipeline), §19 R8. PROJECT §3.3, §3.10, §3.11. Gated by the Vivarium decision
(`.claude/PLAN.md`: "Its result gates M3"). See
[vivarium-contract.md](vivarium-contract.md).

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M3-KIT | M3 kit, including which Vivarium results port and how | Vivarium Phase 5 decision; M1 sign-off | docs | Opus 5.6 |
| M3-DSL | Schema DSL, validator, circuit-compilability by construction | M3-KIT | `polytope-schema` (sim) | 2, Opus 5.6 + senior designer. **Most important package of M3.** |
| M3-GENOME | Taxonomy flattening, validation, mutation, crossover | M3-DSL (gene schema) | `polytope-genome` (sim) | 2, Sonnet 5.6 |
| M3-MORPH | Genome → skeleton → SDF → mesh → skinning → stats | M3-GENOME | `polytope-morphogen` (sim for skeleton/stats; mesh/skin are presentation, see below) | 2, Opus 5.6 verifies |
| M3-ANIM | Gait, IK, balance | M3-MORPH, M2 bodies | `polytope-anim` (**presentation**, spec §16) | 2, Sonnet 5.6 |
| M3-EDIT | Generic schema-driven editors: node-graph, property sheet, voxel-prefab editor | M3-DSL, M1 G-widgets | `polytope-ui` (presentation) | 2–3, Sonnet 5.6 |

**M3-DSL (spec §20.4 rules).** "All value ranges declared with known bit-widths. No
unbounded integers, no floats." All collections have declared maxima; no unbounded
iteration; no recursion (or a declared depth cap); functions total and deterministic;
fixed-point only. Schemas are build-time (§20.1). The output pipeline (§20.2) computes
`circuit_version = hash(circuits)`. In M3 the circuits don't exist yet, so emit a
**structural** compilability check and the canonical schema artifact; M8 adds emission.
Pitfall: anything that "just needs a float" (spec §2: genes are `FxSmall` Q16.16) or a
`Vec` without a max.

**M3-GENOME (spec §9).** `Taxon { parent, defaults, locks }`, `Genome { taxon, genes }`
flattened at authoring time ("runtime never walks a chain"). Trait-level composition with
an explicit conflict policy and validity checker. Canonical genome encoding (PROJECT
§3.10) for content addressing `hash(genome, LOD)`. Mating: gene-wise crossover plus
bounded mutation, using counter-derived RNG.

**M3-MORPH (spec §9 pipeline).** validate → skeleton synthesis (symmetry operator over
limb templates) → implicit volume (metaballs/SDF) → isosurface (**reuse the M1 Surface
Nets**, `polytope-mesh::nets`, which takes a sampled field plus a voxel size, SPEC.md
§9.3) → auto-skin → material → stat derivation → gait. **Class split (proposal):**
skeleton, capabilities and stats are sim (they feed collision and authority, and stats
are disputed by bisection, spec §20.5: "commit the genome hash, derive off-circuit");
volume sampling to mesh and skinning are presentation. The engine `polytope-morphogen`
is therefore two crates, or one sim crate plus a presentation module in `polytope-anim`.
Decide in M3-KIT. Growth: "Scale the *skeleton* and regenerate the field — never scale
the mesh uniformly."

**M3-ANIM (spec §10).** Gait from limb phase graphs, footfall by terrain raycast + IK,
two-bone IK, FABRIK, PD balance. "Foot placement is presentation-domain, so IK may use
floats." "Attack timing is authored per move and constant", so retargeting adjusts pose
only. Vivarium Phase 7 replaces the original Phase 3 runtime with clip retargeting; port
whichever design the Vivarium decision ratifies. **Owner direction:** foot IK uses ground
raycasts against the sim density field (through a bridge read-only view) and is
presentation only. The creature's sim body is a capsule controller (M2-PLAYER) plus
per-bone hitboxes (M3-HITBOX); IK never moves the capsule.

**M3-HITBOX (proposal, owner direction).** Generate per-bone capsule (or box for
plates/shells) hitboxes from the sim skeleton: one capsule per bone along its axis,
radius from the girth gene, with small bones merged. Hitboxes are posed by a **sim-side
coarse pose**, namely the authored move's phase (spec §10: timing constant per move)
sampled at the tick, not by the presentation IK pose, so every client agrees on them.
Slight mismatch with the drawn limb is accepted. Budget (proposal): ≤ 16 hitboxes per
creature. Owner team: W6 with W5. Acceptance: hitboxes for all example genomes cover the
rendered mesh within a few centimetres in the rest pose and in each move's active
frames; posed hitboxes are bit-identical on three platforms.

**M3-EDIT (spec §17).** "The engine ships a node-graph editor that doesn't know what a
spell is; the title supplies the node schema and the skin." Builds on G2 (virtualized
list), G3 (text input) and G5 (focus).

**Acceptance (spec §18).** Three body plans end to end in-engine from genomes; schema DSL
validator rejects every non-compilable construct (one negative fixture per §20.4 rule);
editors render arbitrary schemas; creature generation content-addressed and identical on
three platforms (sim parts gated).

---

## M4 — Authority, crystal substrate, conversion matrix, item/inventory (5 mo)

Spec: §7 (authority), §12 (materials, crystals, economy), §14 (progression), §21
("Item & inventory model" is engine scope, blocks M4).

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M4-KIT | M4 kit, including the item & inventory model spec §21 leaves open | M3-DSL | docs | Opus 5.6 |
| M4-AUTH | Capability model: `Grant`, resolution cache, denies, delegation | M4-KIT | `polytope-authority` (sim) | 2, Opus 5.6 |
| M4-CRYSTAL | Soul/data crystals, items `(soul, data, base material)`, compatibility matrix, compressive bit-width curve, lossy conversions | M4-KIT, M3-DSL | `polytope-material` (sim) | 2, Sonnet 5.6 |
| M4-YIELD | Mining yields attached to deposit depletion (C6 hook) | M4-CRYSTAL | `polytope-sim-core/src/edit*`, `polytope-material` | 1 |
| M4-INV | Item and inventory model, inventory Merkle root | M4-CRYSTAL | `polytope-material` or a new crate (decide in kit) | 1–2 |
| M4-PROG | Race/job/skill/title as authority groups; tiered skill slots | M4-AUTH | `polytope-authority` | 1 |
| M4-OPS | Ops RBAC, separate from in-game authority; audit log of every mint | M4-AUTH | `polytope-tools` / server-side (determinism-relevant) | 1 |

**Key rules from the spec.** §7: "Resolve to a flat capability bitset + scoped override
table on membership change, never per action"; "States are denies"; "Never grant more
than you hold. Depth capped at 3. All delegations expire. Every grant signed and
Merkle-committed". §12: "Bit-width maps through a compressive curve
`effective = base · (1 + k·log₂(1 + raw/scale))`". Implement it in `Fx` with the
`polytope-fixed` `ln` (no libm). "Nothing is 1:1"; drop model is "union, not
intersection" (≈16 data crystals **or** 1–2 soul crystals); "Depletion is per-deposit,
never per-voxel" (already true since C6); crystal spill on death is transfer, not
minting, with PvP loss bounded to 2–3 levels. §14 slot table (Novice 6/0/0 … Demigod
10/6/3).

**Pitfalls.** Provable values (anything entering an M8 circuit: crystal conservation,
authority checks, item provenance, spec §20.5) must be `Fx` and use the **Provable** RNG
path. Rejection sampling can't be arithmetized (PROJECT §2). Signatures and Merkle
commitments over grants need a canonical encoding now, even though proofs come at M8.

**Acceptance (proposal, derived from §7/§12).** Capability check is O(1) bit test for
common verbs (measured); delegation depth/expiry/over-grant rejections deterministic and
replayed; crystal conservation holds across every conversion in a property test; mining
yields replay identically; inventory root joins the world tree with an inclusion path.

---

## M5 — Spell IR/VM + two interfaces; prefab authoring, bake, socket integrity (6 mo)

Spec: §6 (artificer prefabs), §13 (magic), §20.4 (bounded loops).

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M5-KIT | Kit; also the PLAN.md named deferral "Dual Contouring: review at M5" | M4 | docs | Opus 5.6 |
| M5-IR | Spell IR: bounded DAG of typed effect nodes, `repeat N` with declared max, static cost analysis, range ≤ 25 m validated in IR | M3-DSL, M4-AUTH | `polytope-spell` (sim) | 2, Opus 5.6 |
| M5-VM | VM with fuel metering as a runtime backstop; capability check per node at compile and cast time | M5-IR | `polytope-spell` | 1–2 |
| M5-UI | Two of the four interfaces (gesture, incantation, magic circle, enchantment) | M5-VM, M3-EDIT | `polytope-ui`, client | 2 |
| M5-PREFAB | Prefab authoring at chosen resolution, bake (mesh, collider, LOD), content addressing, grow-only library, socket schema | M2-ENTITY, M1 mesher | new crate (kit decides; spec §16 has no prefab crate, so **proposal** `polytope-prefab`, sim for sockets/collider, presentation for bake meshes) | 2 |
| M5-STRUCT | Joint-based structural integrity: socket-pair bond matrix, load as a flow over the member graph, fracture at sockets only | M5-PREFAB, M4-CRYSTAL | prefab crate (sim) | 1–2, Opus 5.6 |

**Key rules.** §13: "Spell = a bounded DAG of typed effect nodes. Not Turing-complete."
"Loops permitted with a compile-time-known maximum. Required, not preferred". "Range is
a validated IR property, not a free parameter — capped at 25 m". §6: socket schema fields
`voxel_resolution`, `sockets`, `structural_role`, `material_bindings`, `bake_stats`;
"Fine voxels live inside prefabs, so the world grid stays uniform at 1 m"; a structure
stores as `(prefab_hash, transform)`; "Bake-time validation mandatory" (triangle and
collider budgets, R17). The M1 mesher is reused at arbitrary resolution (SPEC.md §9.3).

**Pitfalls.** Load-flow solving must be deterministic (fixed iteration count or an exact
integer flow algorithm, sorted graph). Spell cost must be statically computable because
M8 makes it schema-dependent in-circuit (§20.5).

**Acceptance (proposal).** Every valid spell compiles to a fixed-size cost; an unbounded
loop or a > 25 m range fails static validation; prefabs bake deterministically
(content hash identical on three platforms); a structure fails at the weakest socket in
a replayed scenario.

---

## M6 — Combat, prediction, small-scale multiplayer: the fun gate (7 mo)

Spec: §8.9 (combat netcode), §10 (authored move timing), §21 (combat model is title
content; engine constraints aren't), §18 ("Build an internal playable at M6 even if it
hosts twelve people and looks terrible"), §19 R23, R25.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M6-KIT | Kit | M4, M5 | docs | Opus 5.6 |
| M6-NET | Transport: client↔authority, input windows, small-scale sessions | M6-KIT | `polytope-net` (determinism-relevant), `polytope-netsim` scenarios | 2, Opus 5.6 |
| M6-PREDICT | Local prediction, attacker-authoritative hit registration within a bounded reconciliation window, authority correction | M6-NET | `polytope-net`, sim-core | 2 |
| M6-COMBAT | Title-one combat in **its own crate with a clean seam** (spec §21, R25) | M6-PREDICT, M3-ANIM (authored timing) | title crate | Title team |
| M6-STAMINA | Stamina plumbed through the authority system | M4-AUTH | `polytope-authority` | 1 |
| M6-PLAYABLE | Internal playable, ≤ 12 players | all above | client | Everyone |

**Hit detection (owner direction).** Use the proven approach: per-bone capsule/box
hitboxes (M3-HITBOX) tested against the attack's hit volume (a swept capsule or box
attached to the weapon or limb) during the move's **active frames**, using M2-HITBOX's
deterministic queries. Combined with §8.9 ("attacker-authoritative hit registration
inside a bounded reconciliation window, authority correction after"), small
disagreements between what a player saw and what the authority confirms are tolerated
within that window, as in other action games. Hitboxes, not render meshes, decide hits.

**Pitfalls.** Wind-up/active/recovery frame counts come from the move, never the
skeleton (§10). Every network path is tested in `polytope-netsim` with fault injection
first (spec §2 harness; M0 G2). Interaction range 25 m stays enforced in the sim.

**Acceptance.** The fun gate is a human judgment: internal playtest with the playable.
Engineering acceptance (proposal): prediction mismatches reconcile within the declared
window in netsim under 5% loss and 150 ms latency; replay of a multiplayer session is
bit-identical across platforms.

**Start now (outside the repo):** combat-feel prototyping, R23 ("prototype long before
M6", spec §22).

---

## M7 — Chunk sharding, boundary bands, transit, interest management (9 mo)

Spec: §3 (radii, caps, transit pass, special shards), §8.1–8.4, §8.10, §8.11, §19 R9.
PLAN.md named deferrals due at M7: seam blending for hot-inserted chunks; the
multiplayer rule for distant edited terrain.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M7-KIT | Kit | M6 | docs | Opus 5.6 |
| M7-AUTHORITY | Per-chunk authority actor: sequencing non-monotone state, deterministic tiebreak (sequence order, then lower session ID) | M7-KIT | `polytope-server` (determinism-relevant) | 2–3, Opus 5.6 |
| M7-FOREIGN | Ownership follows the object: home authority → signed foreign op → object authority; authority leases for engagements | M7-AUTHORITY | `polytope-server`, `polytope-net` | 2 |
| M7-TRANSIT | Two-phase transit with exit certificate `(player, inventory_merkle_root, authority_state_root, exit_tick, signature)`; transit-pass flag rules | M7-AUTHORITY, M4-INV | `polytope-server` | 2 |
| M7-BAND | Boundary band (126 m) dual read subscription; prefetch = band + max_speed × 2 s | M7-AUTHORITY | `polytope-net`, client | 1–2 |
| M7-INTEREST | Interest management as a security control: clients receive only what their senses justify | M7-BAND, M3 genome senses | `polytope-server` | 2 |
| M7-COLOC | Co-locate adjacent chunk actors in 4×4 blocks per machine | M7-AUTHORITY | `polytope-server` | 1 |
| M7-SEAM | Seam blending for hot-inserted chunks via the descriptor's reserved blend-profile field | M7-KIT | `polytope-worldgen` (sim) | 1, Opus 5.6 |
| M7-PERSIST | Server-side `ChunkStore` backend; transient vs durable split; pinned archival replicas; per-chunk policy `Unbounded / DecayAfter / ReclaimIfUnvisited` | M7-AUTHORITY | `polytope-store` (new backend) | 1–2 |
| M7-LOAD | Cap load test toward 200–400 per chunk; verify actor co-location | all above | tooling | 1 |

**Key rules.** §3: content floor 200 players per chunk; "No overflow layering, ever";
transit-pass details (don't eject when the flag clears at cap; admit nobody until it
drains). §8.2: "all damage to B sequences at B's authority regardless of source". §8.4:
"Interest management is a security control, not an optimization." §8.10: transient state
"Never durable".

**Pitfalls.** The M1 edit addressing (ROADMAP Q8) and reach validation must already be
world-level and sim-side (PROJECT §3.6). Seam blending must not change existing chunks'
generated roots (invariant 14).

---

## M8 — Verification tiers, aggregation tree, VDF, escrow, circuit pipeline, behavioural ML (7 mo)

Spec: §8.5–8.8, §15, §20, §19 R19, R20, R22.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M8-SPIKE | **VDF step-rate spike on the hardware floor** ("Needs a step-rate spike on the hardware floor before M8 commits") | — (start during M6/M7) | prototype | 1, Opus 5.6 |
| M8-KIT | Kit | M7, M8-SPIKE | docs | Opus 5.6 |
| M8-COMMIT | ~150-byte per-window commitments `(chunk_id, window_id, state_merkle_root, input_log_hash, vdf_output, signature)`; 24 h / 2–5 sessions retention | M8-KIT | `polytope-net`, `polytope-proof` | 2 |
| M8-AGG | Commitment tree by default, proof tree on demand; 16-way layer-1 leaders; ≤ 2 player-borne layers; leader election by measured fold throughput with opt-out; straggler rule; k = 5–8 random auditors | M8-COMMIT | `polytope-net`, `polytope-server` | 2–3 |
| M8-TIERS | Tier 0 authority timestamps; Tier 1 ~5% sampled re-simulation; Tier 2 bisection fraud proofs with cost-adjudicated escrow; Tier 3 ZK circuits | M8-COMMIT | `polytope-proof` (sim for circuits) | 3, Opus 5.6 |
| M8-CIRCUITS | Circuit pipeline from schemas (§20.2), `circuit_version`, retention = challenge validity window (propose 7 days) | M3-DSL, M8-TIERS | `polytope-proof` | 2, Opus 5.6 |
| M8-VDF | Wesolowski VDF, one chain per chunk | M8-SPIKE | `polytope-proof` | 1 |
| M8-ML | Behavioural ML on input logs; review quorum 2 of 3; never auto-ban on state anomaly; delayed ban waves | M8-COMMIT | server-side tooling | 1–2 |

**Key rules.** §20.5 in-circuit set: movement bounds, crystal conservation, authority
check, item provenance (schema-independent); craft resolution, spell cost
(schema-dependent); stat derivation "Keep out of circuit". §2: "Fixed-point is required
only for values entering a Plonky2 circuit". The M0 `polytope-field` (Goldilocks/Poseidon)
and the Provable RNG path are the foundation. §8.6 "The tree does not order": chunk
authorities remain. §15: "Never auto-ban on state anomaly."

**Acceptance (proposal).** A section inclusion path verifies in-circuit against a
committed root (the property M1 demonstrated off-circuit, SPEC.md §6.4); a bisection
dispute terminates in a single-tick re-run on three platforms; the VDF rate is within the
±10–20% slop on the hardware floor.

---

## M9 — Three-tier ecosystem, full food web, remaining body plans (8 mo)

Spec: §11, §9, §12 (livestock yields 1/2–1/3 of mining). PROJECT §3.8.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M9-KIT | Kit | M3, M7 | docs | Opus 5.6 |
| M9-TIERS | Tier A full agents within 64 m (~150–250 per player region); Tier B coarse 1 Hz (~5,000 per region); Tier C statistical per-cell counts | M9-KIT | `polytope-ecology` (sim) | 2–3 |
| M9-DERIVE | `state = f(seed, tick) ⊕ event_log`; derive rolls as `hash(world_seed, chunk_id, entity_id, tick_bucket)`; promotion = derive and instantiate; demotion writes the drift delta; weekly log rebasing | M9-TIERS | `polytope-ecology` | 2, Opus 5.6 |
| M9-FOOD | Food graph over taxa, trophic levels, guide fields (blurred per-resource potentials) | M9-TIERS | `polytope-ecology` | 1–2 |
| M9-MATING | Crossover + bounded mutation, gating on hunger/health/proximity/season; attractor-damped drift | M3-GENOME | `polytope-genome` | 1 |
| M9-PLANS | Remaining body plans (spec target: 12–18 across 50–200 species, from Vivarium's SPEC §1) including aquatic and flying (PROJECT §3.11) | M3-MORPH | genome/morphogen/anim | 2 |
| M9-ROUTE | Capability-aware routing (max step, gap, slope, swim depth, flight ceiling as racial traits, PROJECT §3.11) on the voxel world | M2-COLLIDE, Vivarium 4b/7.5 | `polytope-ecology` (sim) | 1–2 |
| FLUID-FLOW | **Flowing water (owner requirement 2027-01-01, must ship before launch).** Water spreads, drains and fills by a deterministic integer update of each liquid voxel's fill level (the density byte, M2 D-2): fixed order, fixed per-tick budget per chunk, hashed like any edit; a mined dam drains. No float fluid solver in sim; surface animation is presentation | M2 C5 (water material), M7 (per-chunk authority sequencing of flow) | `polytope-voxel`, `polytope-sim-core` or a new `polytope-fluid` (sim) | 1–2, Opus 5.6 design |

**Key rule.** §11 "Derive, never choose": a client must never pick a random value. Use
counter-derived RNG only.

---

## M10 — Renderer GI, tiered quality (6 mo)

Spec: §5. PLAN.md named deferral: Transvoxel LOD stitching replaces skirts (due M10).
PROJECT §3.7.

| WP | Goal | Depends on | Crates (class) | Team/model |
|---|---|---|---|---|
| M10-KIT | Kit | M1 (light path) | docs | Opus 5.6 |
| M10-PROBES | DDGI-style sparse probe grid: 2 m spacing in surface-adjacent cells, hash-indexed, Morton-ordered; cascades 2/8/32 m camera-centred clipmap; Chebyshev visibility; invalidation radius 3–4 voxels on edit | M10-KIT, E4 light-dirty path | `polytope-render` (presentation; spec §16 name; **proposal**: rename or split `polytope-mesh`) | 2 |
| M10-TIERS | Low (baked/static SH), Medium (world-space SH cache, 1 bounce), High (2–3 bounces, SSR components) | M10-PROBES | `polytope-render` | 2 |
| M10-TRANSVOXEL | Transvoxel-style LOD stitching replacing skirts | — | `polytope-mesh` | 1 |

Rule: "Two independent schedules. Mesh rebuild is synchronous on voxel change … Lighting
recalculation queues separately, resolved over 1–2 s across frames." Reference: Majercik
et al., DDGI. SSR per-triangle components are "deferred to post-M10".

---

## M11 — Sieges, cities, dungeons, governance, review tooling (10 mo)

Spec: §3 (special shards, per-chunk-type cap policy), §7 (ops RBAC), §15 (review quorum).

| WP | Goal | Depends on |
|---|---|---|
| M11-CITY | City/hub chunks: elastic cap + crowd LOD; `MINE`/`EDIT` denied by region-scoped authority; city crowd-LOD load test | M7, M4-AUTH |
| M11-DUNGEON | Dungeons instanced by party, scoped to a DM/owner grant | M7, M4-AUTH |
| M11-SIEGE | Siege dedicated high-capacity shards with reduced fidelity, spawned on declared war | M7, M5-STRUCT |
| M11-GOV | Governance: territory/guild authority grants (OR-set membership, §8.1) | M4-AUTH |
| M11-REVIEW | Review tooling for flag → quarantine → human review → delayed ban waves; deterministic replay viewer for reviewers | M8-ML |

---

## M12 — Content, balance, hardening, launch (12+ mo)

Spec §18, §21 (title scope: combat model, gene content, material vocabulary content,
spell node content, biome content, quest/NPC systems, reference schema; audio is engine
scope, "Late"). Work packages are defined by the title team at M12-KIT. Engine-side
packages: **M12-AUDIO** (engine audio, spec §21), **M12-LOAD** (1M CCU capacity
validation against §8.11), **M12-POLICY** (publish the challenge/circuit retention window
as player-visible policy, §20.3; state the private-network trust model in the product,
§1).

---

## Cross-milestone parallelism summary

| Can run in parallel | Why |
|---|---|
| M2 (physics) ‖ M3-DSL (schema) | No shared crates; the DSL is pure design plus validator |
| M3-EDIT ‖ M3-MORPH | UI vs sim/presentation pipeline |
| M4-AUTH ‖ M4-CRYSTAL | Both need only M3-DSL |
| M5-IR ‖ M5-PREFAB | Spells vs building |
| M8-SPIKE ‖ M6/M7 | The VDF spike must finish **before** M8 commits |
| M10 ‖ M4–M9 | Renderer depends only on M1's light-dirty path |
| Combat-feel prototype ‖ everything | Taste risk, start now (spec §22) |
