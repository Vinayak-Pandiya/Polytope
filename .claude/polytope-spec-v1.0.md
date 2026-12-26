# Polytope — Engine Specification v1.0

**Final. Supersedes all prior drafts and addenda.**

Polytope is a base engine for multiple MMO RPG titles under one studio. §1–§20 are decided and buildable. §21 lists what remains unspecified and who owns it. §22 is the concrete M0 kickoff.

---

## 1. Product definition

A voxel MMO RPG engine in which biology, materials, magic, and permission are editable data rather than hardcoded content, and progression is measured in authority over the world's rules rather than in stat numbers.

**Pillars**

1. Everything is a config, and configs are legible.
2. Power is authority, not numbers. Levelling grants permission to do previously impossible things.
3. The world is generated, then edited, and the edits persist.
4. Verification without central resimulation. The server arbitrates and samples; it does not run the world.

**Non-goals.** Photoreal graphics — stylised, coherent, cheap; "good, not best." Scientific accuracy in biology — a legible caricature. Mobile clients at launch.

**Shape.** Mining and crafting from Minecraft and Valheim; combat from Souls-likes; characters and progression from D&D and Baldur's Gate.

**Deployment modes.** Players connect to *networks*, not servers.

| | Maintained network | Private network |
|---|---|---|
| Rules | Server-enforced, soft bans | Community-enforced |
| Client integrity | Kernel anti-cheat available | Unavailable |
| Behavioural detection | Yes | No |
| Schema | Studio-published | Pre-built, chosen from published set |
| Ladder | Ranked within tier | None |
| Character | Not portable across tiers | Not portable across tiers |

Serverless is Minecraft-private-server trust, not competitive-matchmaking trust. State this in the product; don't let players discover it.

---

## 2. Determinism & numerics

Determinism is load-bearing for PvE, not only anti-cheat. If two clients compute different outcomes for a falling tree, the conflict escalates, the arbiter must re-simulate, and the scaling premise collapses. Determinism is what makes disputes *rare*.

**Determinism ≠ fixed-point.** IEEE-754 `f64` basic operations are exactly specified and correctly rounded on all conforming hardware. Fixed-point is required only for values entering a Plonky2 circuit, since circuits are finite-field arithmetic.

| Domain | Numerics |
|---|---|
| Physics, collision, rigid bodies | `f64`, strict IEEE |
| Provable claims (Tier 3) | Fixed-point `i64` Q32.32 |
| Boundary | Quantize positions to the fixed-point grid at window close; prove movement bounds on quantized deltas with slack |
| Presentation | `f32`, never authoritative |

Also `FxSmall` = `i32` Q16.16 for stats and gene values; `FxAng` = `i32` full-circle wrap for angles.

**Rules, CI-enforced in sim crates:**

- No `f32::mul_add` / `f64::mul_add`. Rust defaults to strict IEEE with no contraction, so FMA only enters via explicit calls or via a dependency — audit dependencies, don't assume.
- No `-C target-feature=+fma` combined with autovectorization over reducible float loops.
- No platform libm. In-repo CORDIC/LUT `sin`, `cos`, `atan2`, `exp`, `ln`. (`sqrt` is IEEE-exact and may use the intrinsic.)
- No `HashMap`/`HashSet` iteration. `BTreeMap` or sorted `Vec`.
- No unordered parallel reduction. Deterministic partition, fixed merge order.
- Counter-based PRNG seeded `hash(world_seed, tick, entity_id, purpose)`. No global stream.
- Entity iteration by stable sorted ID, never ECS storage order.
- Dependency lint: presentation crates may never be imported by sim crates.

**Harnesses, both at M0:**

- Record/replay with bit-identical cross-platform CI: x86-64 Linux, x86-64 Windows, aarch64 macOS.
- Turmoil-style deterministic network simulation: virtual time, seeded RNG, in-memory sockets, fault injection for loss, latency, partition, reorder.

One harness serves both jobs. If this isn't green from day one, every later system inherits nondeterminism you can't find.

---

## 3. World structure

**Chunk** = shard unit, consistency domain, and simulation unit. **S = 1024 m** square.

- 1024 base voxels per side; divides into 32 meshing chunks of 32 voxels.
- Stable ID with mutable coordinates, so live insertion doesn't renumber the world.
- Explicit adjacency graph — enables wrap-around topology and hot-patch insertion.
- Dormant chunks are not instantiated (virtual-actor pattern), so chunk count is nearly free.

**Radii**

| Radius | Value | Governs |
|---|---|---|
| Simulation bubble | 64 m | What a client sees and simulates |
| Max interaction range | 25 m | What a player can affect — **enforced in spell IR static validation** |
| Boundary band | 126 m | Dual *read* subscription; ~23% of chunk area |
| Subscription prefetch | band + (max_speed × 2 s) | Subscribe before entering the band |

**Player cap.** Variable per chunk, live-tunable — an admission check in the authority actor with no protocol implications. **Committed content-design floor: 200.** Content must work at 200; anything above is headroom, never a dependency. Measure toward 200–400 at M7.

**At cap — per chunk type. No overflow layering, ever.**

| Chunk type | Policy |
|---|---|
| City / hub | Elastic cap + crowd LOD. Combat and editing disabled there, so lost fidelity is free. |
| Wilderness | Hard cap + transit pass |
| Contested spawn | Hard cap + queue. Guild camping is an accepted political dynamic. |
| Dungeon | Instanced by party |
| Siege | Dedicated shard |

**Transit pass.** Players entering a full chunk in motion are admitted above cap with movement-only capability — no `MINE`, `EDIT`, `ATTACK`, `LOOT`, `TRADE`. Single membership list with a `transit` flag.

| Flag set | Flag clears |
|---|---|
| Admitted over cap while moving | Any capability-requiring action attempted |
| Continuous movement toward an exit | Attacked by mob or player |
| | Stationary dwell > 30 s |

When the flag clears at cap, **do not eject** — being attacked while unable to fight back is worse than brief over-cap. The chunk goes over cap and **admits nobody at all** until it drains.

**Special shards.** Cities: `MINE`/`EDIT` denied by region-scoped authority. Dungeons: scoped to a DM/owner grant. Sieges: dedicated high-capacity shards with reduced fidelity, spawned on declared war, built late.

**Persistence.** Procedural seed + delta log. Per-chunk policy `Unbounded | DecayAfter(d) | ReclaimIfUnvisited(d)`. Pinned archival replicas mandatory regardless of P2P replication — cold state must not be able to vanish.

---

## 4. Voxels, meshing, physics

- 1 m base voxel, uniform world grid, sparse chunk tree, palette-compressed, LOD octree above base.
- **Surface Nets or Dual Contouring** — smoother output and far fewer triangles than Marching Cubes.
- Chunk-entity promotion: a player-designated voxel group becomes one rigid body with a precomputed convex-decomposition collider.
- **Rapier fork**, `f64` feature, determinism-audited: pinned toolchain, nondeterministic iteration stripped, transcendentals replaced, broadphase ordering fixed, bit-identical replay test. Rust-native, no FFI to Plonky2.
- Destruction fidelity = the forked engine's envelope. Structural failure happens at prefab sockets (§6), not via stress simulation inside members.

---

## 5. Rendering

| Tier | Hardware | Lighting |
|---|---|---|
| Low | 4-core, iGPU | Baked/static SH, analytic lights only, no SSR |
| Medium | 6-core, GTX 1060 / RX 580 | World-space SH cache, 1 bounce, no SSR |
| High | 8-core, RTX 3060+ | Full pipeline, 2–3 bounces, SSR components |

**Two independent schedules.** Mesh rebuild is synchronous on voxel change — a mined block disappears instantly, rendering on its first frame with inherited neighbour lighting. Lighting recalculation queues separately, resolved over 1–2 s across frames.

**Probes: sparse world-space grid, DDGI-style.** Not per-vertex — greedy meshing merges coplanar faces without bound, so a flat 30×30 m wall yields four vertices for 900 m² of lit surface while a noisy cave yields hundreds. Probe density would be inverted from need, and probe identity destroyed on every mesh rebuild.

- Uniform 2 m spacing, allocated only in cells adjacent to a surface. Hash-indexed, Morton-ordered.
- Cascades, not octree refinement: 2 m near, 8 m mid, 32 m far, camera-centred clipmap.
- Per-probe depth (Chebyshev visibility) so probes inside rock don't leak light.
- Invalidation radius 3–4 voxels on edit; untouched probes keep serving.

Reference: Majercik et al., *Dynamic Diffuse Global Illumination with Ray-Traced Irradiance Fields*. SSR per-triangle components deferred to post-M10.

---

## 6. Building — artificer prefabs

Artificers author prefabs at a resolution of their choosing; prefabs are baked (meshed, collider-generated, LOD-generated), content-addressed, and published to a grow-only library. **Fine voxels live inside prefabs**, so the world grid stays uniform at 1 m. A built structure stores as `(prefab_hash, transform)` pairs.

**Socket schema is engine-defined and mandatory**, so prefabs from different authors interoperate: `voxel_resolution`, `sockets` (named, oriented, typed), `structural_role`, `material_bindings`, `bake_stats`.

**Structural integrity — joint-based.** Member stress capability derives from its material's crystals. A **socket-pair bond matrix** gives joint strength per material pairing: same-material bonds behave near-monolithic; wood-to-metal weaker than metal-to-metal; wood-to-earth weaker again. Load propagates as a flow problem over the member graph; a joint fails when load exceeds bond strength. **Fracture at sockets, never inside members** — a graph problem, not finite-element analysis.

**Bake-time validation mandatory.** Triangle and collider budgets, or one player's 500k-triangle door drops frames for everyone who passes it. Same moderation pipeline as player genomes.

---

## 7. Authority system

Capability-based. The spine of the game — races, jobs, titles, death states, undead, miracles, and animated trees all fall out with no special-casing.

```
Grant {
  subject:     SubjectRef,        // player | group | title | item
  verb:        VerbId,
  object:      ObjectScope,       // Self | Entity(id) | Region(aabb) | Class(taxon) | Any
  constraints: Vec<Constraint>,   // magnitude cap, cooldown, expiry, charges, condition
  source:      GrantSource,       // group | title | delegation(from, depth) | admin
}
```

Effective authority = union of grants from race, job, titles, guild/territory, item-borne, and temporary delegations, minus explicit denies. **States are denies** — `dead`, `paralysed`, `silenced`, `incorporeal`.

**Performance.** Resolve to a flat capability bitset + scoped override table on membership change, never per action. Common verbs are a single bit test; scoped verbs hit a small sorted table. Event-invalidated, never polled.

**Delegation.** Never grant more than you hold. Depth capped at 3. All delegations expire. Every grant signed and Merkle-committed so a circuit can verify capability-at-tick.

**Miracles** are a delegation with a single charge and short TTL, requested by the invoker and signed by the grantor. No special mechanism.

**Schema authority.** The property *vocabulary* is build-time and engine-validated — the physics must understand a property to simulate it, and circuits are compiled against it (§20). What players manipulate at runtime is **bindings and composition**: grafting an existing property slot onto a new substrate, merging data crystals, splitting and recombining souls. That is instance data, unrestricted modulo the compatibility matrix, and it never changes the schema. Defining a genuinely new property type is a maintenance-window operation, not a player action.

**Ops RBAC is a separate system.** `root` (schema + infra, two-person rule for destructive ops), `content` (taxa, materials, quests, biomes), `liveops` (events, economy, no schema), `support` (player state repair, no schema), `readonly` (analytics). Every mint of in-game authority is immutably audit-logged. **Ops accounts never hold elevated in-game power in normal play** — that is how MMOs lose player trust permanently.

---

## 8. Networking & verification

### 8.1 Consistency model

**The chunk is the consistency domain.** Monotone state replicates freely with no ordering. Non-monotone state is sequenced by a per-chunk authority.

| Monotone — free replication | Non-monotone — needs ordering |
|---|---|
| Genome library (grow-only, content-addressed) | Crystal balances |
| Spell DAG library | Item ownership |
| Prefab library | Voxel mining conflicts |
| Titles, achievements, reputation | HP, damage, death |
| Market listings, guild membership (OR-sets) | Authority revocation, kill credit, loot |

**Conflict resolution:** deterministic tiebreak — sequence order, then lower session ID.

### 8.2 Ownership follows the object, not the actor

**Home authority** = the chunk the player's body is in. Single write connection, sole sequencer for that player. **Object authority** = the chunk containing the thing being affected.

Cross-boundary op: player → home authority (capability + precondition check) → signed **foreign op** → object authority (sequences against its own state) → result returns **directly to the player**, already subscribed inside the band.

This removes the corner problem and **mostly replaces combat pinning** — all damage to B sequences at B's authority regardless of source, so kill-credit duplication cannot arise. Pinning survives only as an **authority lease on a moving entity**: freeze B's object authority for the engagement even if B crosses. Lease expires → engagement dissolves → no loot. Fails safe.

**Co-locate adjacent chunk actors** in 4×4 blocks per machine, migration preserving spatial locality, so the forwarding hop is usually in-process.

### 8.3 Transit

Two-phase with an exit certificate, so a player is never live in two authorities:

1. Client requests entry to B. 2. B checks cap, issues admission token. 3. A releases, emitting signed `(player, inventory_merkle_root, authority_state_root, exit_tick, signature)` and refuses further ops. 4. B admits against the certificate. Certificate times out; A reclaims on failure.

### 8.4 Peer topology inside a chunk

| Ring | Who | Transport | Rate |
|---|---|---|---|
| Combat | ~8 nearest / engaged | Direct peer UDP, unreliable, NAT hole-punched | 20–30 Hz, full action data |
| Visible | Within perception radius | Relayed via authority or elected relay peer | 5–10 Hz, position + coarse state |
| Chunk | Everyone else | Summary/delta sync | On change |

**Interest management is a security control, not an optimization.** A client receives only what its senses justify — creature hearing and sight ranges are already in the genome schema. Only defence against ESP-class cheats. Ships with M7.

### 8.5 Commit always, prove on demand

Submit a ~150-byte commitment per window: `(chunk_id, window_id, state_merkle_root, input_log_hash, vdf_output, signature)`. The client retains the input log and generates a proof only when sampled or challenged. Failure to produce is conviction.

| | Proof-every-window | Commit + prove-on-demand |
|---|---|---|
| Client upload | ~33 KB/s | ~50 B/s |
| Server ingress @ 1M CCU | ~267 Gbps | ~400 Mbps |
| Client proving CPU | Continuous background core | Idle until challenged |

Retention: 24 h, or the last 2–5 sessions.

### 8.6 Hierarchical aggregation

**Commitment tree by default; proof tree on demand.** A layer-1 leader collects 16 commitments, builds a Merkle root, forwards one — hashing, effectively free. When a flag fires, the subtree under suspicion produces real proofs and recursive folding runs over that slice only.

- **Max 2 player-borne layers, configurable, 1 by default.** A Plonky2 recursive verifier circuit is ~10⁵ gates, so folding 16 children is 1–3M gates — seconds of proving on a machine running a Souls-like at 60 fps. Layer 2+ is edge infrastructure.
- **Leader election weighted by measured fold throughput, with opt-out.** An unrefusable performance cost is a reason to quit.
- **Reward: cantrip cooldown recharge.** Non-tradeable, so no RMT vector; self-limiting. Tied to *verified fold output*, never claimed work.
- Straggler rule: collection timeout, fold what's present, mark absent members **uncertified** — silence buys no finality.
- Backup leader promotes on failure; new backup elected.

**Two groupings, two rules:**

| Function | Grouping |
|---|---|
| Action dissemination | **Proximity.** Collusion is harmless — it's data distribution. |
| Attestation | **Proximity tree + k random auditors (k = 5–8), unpredictably seeded, rotated.** Collusion is the whole threat. |

Without assigned auditors, a guild that stands together forms its own group, elects its own leader and backup, and certifies whatever it likes.

**The tree does not order.** Folding proves each sub-claim individually valid, not that they're mutually consistent. Chunk authorities remain.

### 8.7 Verification tiers

0. **Authority-issued timestamps** — the clock, not a detector.
1. **Sampled re-simulation**, ~5% of windows, unpredictably seeded.
2. **Bisection fraud proof** terminating in a single-tick re-run. Escrow at stake, **cost-adjudicated** so flag-spam isn't a viable DoS. Server-only at launch; peer challenges later.
3. **ZK circuits** for movement bounds, crystal conservation, craft resolution, item provenance, authority checks.

**Flag-driven priority.** Server verifies flagged proofs first and defers the rest; peer pre-verification grants provisional finality. Server work scales with flag rate, not population.

**Challenge validity window = circuit retention window** (§20.3). A challenge raised after the relevant circuit is retired is not a valid challenge.

**Provisional finality is tiered:**

| Operation class | Finality required |
|---|---|
| Movement, combat, cosmetic | Peer attestation |
| Voxel edits, gathering | Provisional, revertible |
| Item/crystal transfer, authority grant, level change | k independently-assigned attestations, or server confirmation |

### 8.8 Clock — Wesolowski VDF

Chained per window: output of N seeds N+1. Producing the chain proves sequential work happened, therefore that wall time elapsed.

| Attack | Caught by |
|---|---|
| Claim *more* ticks elapsed | VDF chain — can't produce the work |
| Claim *fewer* ticks between positions | Movement-bound circuit — `d/Δt > v_max` fails |

Two-sided bound; neither alone suffices.

**One chain per chunk, not per player.** Produced by the authority (server mode) or a rotating elected peer (private). Amortizes across 200+ players and gives a shared timeline within the chunk. Calibrate step count against a benchmarked reference; accept ±10–20% slop.

**Known risk:** VDF step rate varies with CPU. Needs a step-rate spike on the hardware floor before M8 commits.

### 8.9 Combat netcode

Local prediction, attacker-authoritative hit registration inside a bounded reconciliation window, authority correction after. Hit registration is not provable in real time — arbitrated after the fact, acceptable because the window is short and the stake is HP, not items.

### 8.10 Persistence and bandwidth

**Split ordering from persistence.** Naive op logging is 200 MB/s and 17 TB/day at 1M CCU.

| Class | Examples | Storage |
|---|---|---|
| Transient | Damage numbers, positions, projectile spawns, animation events | In-memory ring buffer for ordering, discarded after finality. **Never durable.** |
| Durable delta | Voxel edits, ownership transfer, crystal balance, authority grant, library publication | Append to durable log, compacted into snapshots |

Durable deltas are 2–5% of ops — ~5 MB/s, ~400 GB/day.

**Relay** is ~23 Gbps at 1M CCU (12% NAT failure). Prefer peer-relay through a connected neighbour before server TURN; drop relayed players to 10 Hz.

### 8.11 Capacity

Per commodity machine (32 cores, 128 GB, 10 Gbps):

| Function | Capacity |
|---|---|
| Chunk authority | ~50,000 players |
| Edge aggregation (commitment mode) | ~200,000+ |
| Edge aggregation (proof mode) | ~49,000 |
| Relay (TURN) | ~40,000 |

**~40,000–50,000 concurrent players per machine.** 1M CCU ≈ 20–25 machines for core functions plus edge capacity. A traditional simulating MMO manages 1,000–3,000 per machine — a **15–50× improvement**.

**What breaks first**, in order: player-cap queues at popular chunks (social geography, not compute); persistence write volume if transient/durable isn't split; relay bandwidth; chunk-authority hot spots under siege; verification CPU, comfortably last.

---

## 9. Biodiversity

Taxonomy provides defaults by inheritance with unoverridable `locks`; inheritance resolves at authoring time into a flat genome, so runtime never walks a chain.

```
Taxon  { parent: Option<TaxonId>, defaults: GeneMap, locks: Vec<GeneKey> }
Genome { taxon: TaxonId, genes: GeneMap }   // flattened, complete
GeneSchema { key, type, range, unit, mutability, dependencies }
```

**Mixing is trait-level composition**, not class inheritance — insect shell on a large mammal is the diamond problem and single inheritance can't express it. Explicit conflict policy plus a validity checker rejecting incoherent combinations.

**Pipeline:** validate → skeleton synthesis (symmetry operator over limb templates) → implicit volume (metaballs/SDF around bones) → isosurface (**reuse the voxel Surface Nets code**) → auto-skin (bone-heat / distance falloff) → material assignment → stat derivation → gait.

**Caching:** content-addressed by `hash(genome, LOD)`. Generate once, share the hash so peers regenerate identically.

**Growth:** genes store adult values; a curve scales a subset by age. Scale the *skeleton* and regenerate the field — never scale the mesh uniformly, or juveniles look like shrunken adults.

**Moderation:** admin-validated in server mode; community-config in private networks.

---

## 10. Procedural animation

Gait synthesis from limb phase graphs (bipeds 0.5 offset, quadrupeds trot/pace/gallop, hexapods tripod), derived from a gene table rather than hand-authored per creature. Footfall planning by terrain raycast + IK. Two-bone analytic IK for 2-joint limbs, FABRIK for longer chains. PD balance controller over the support polygon.

**Attack timing is authored per move and constant.** Wind-up, active, and recovery frame counts come from the move definition, never the skeleton. Procedural retargeting adjusts pose only. Souls-like parry windows depend on this absolutely.

Foot placement is presentation-domain, so IK may use floats.

---

## 11. Ecosystem

| Tier | Where | Simulation | Budget |
|---|---|---|---|
| A — Full agent | Within 64 m of a player | Full physics, mesh, animation, behaviour | ~150–250 per player region |
| B — Coarse agent | Loaded chunks beyond A | Position, hunger, health, target; 1 Hz | ~5,000 per region |
| C — Statistical | Unloaded regions | Per-cell population counts | Unbounded |

**Derive, never choose.** Every roll seeds as `hash(world_seed, chunk_id, entity_id, tick_bucket)`. If a client chose the random value it would re-roll until its cattle survived and its rival's herd didn't; a proof of correct computation *given* r says nothing about how r was picked.

Once rolls are derived, **the coarse tier needs no computation, no proofs, and no bandwidth.** Any peer evaluates creature state at tick T in O(1); there is exactly one possible answer. Same trick as procedural terrain: you don't store the mountain, you regenerate it.

**`state = f(seed, tick) ⊕ event_log`**, where the log holds only non-derivable events — nearly all player-caused.

| Derivable, no storage | Event log, ordered by chunk authority |
|---|---|
| Wandering, migration, foraging | Player kills a creature |
| Population growth curves | Player harvests a plant |
| Predation rates | Player tames or breeds |
| Weather, seasons, spawn timing | Terrain change altering habitat |
| Which individuals materialize where | **Creature demoted from realtime with drifted state** |

**Promotion is trivial** — derive at the promotion tick and instantiate. **Demotion is the reconciliation problem**: a realtime-simulated creature has diverged, so write the delta into the log.

**Log rebasing:** periodically fold accumulated events into a new seed offset so the derived baseline absorbs history and the log resets. Weekly per chunk, during low activity.

**Food graph:** directed over taxa, edge weights = predation preference, trophic levels derived. **Guide fields:** per-resource scalar potentials, blurred and cached; creatures sample the gradient with noise, producing emergent trails.

**Mating:** gene-wise crossover + bounded mutation, gated on hunger/health/proximity/season. **Genetic drift configurable**, default attractor-damped.

---

## 12. Materials, crystals, economy

**Unified substrate.** One unit type carrying either a property (soul) or work (data/mana). Forms: bound in HP, bound in an item, bound in a genome, free/tradeable, latent in food.

- **Soul crystal = a type.** Which property slots exist, and the bit-width cap per slot.
- **Data crystal = the values.**
- **Item = (soul, data, base material)** with a soul↔material compatibility matrix.
- **Levelling an item** raises data values; **level cap** is the soul's bit-width.
- **Enchanting** grafts a slot from one soul onto another. **Alchemy** does so across an incompatible pairing, at a cost.

**Bit-width maps through a compressive curve.** `effective = base · (1 + k·log₂(1 + raw/scale))`. Raw 8-bit vs 16-bit is a 256× ratio; unmapped, legendary items delete the difficulty curve. Mapped, a 16-bit soul reads as ~2× in play while remaining "double the bits" in fiction and in the crafting UI.

**Nothing is 1:1.** Conversion between forms is lossy and directional. The losses are the economy sinks.

**Faucets:** mining is primary; **livestock yield 1/2–1/3 of mining**, since husbandry also produces dairy, meat, and hides. Worldgen sets per-region deposit richness via noise, creating natural mines and resource geography. Species carry per-taxon yield profiles, making husbandry and taming economic activities.

**Drop model — union, not intersection.** A mining roll yields *either* ~16 data crystals *or* 1–2 soul crystals, never both. Rolled against a per-material maximum, with some outcomes withheld to preserve anticipation.

**No per-instance data on terrain.** Material-level flyweight property records. Instance data only on items, creatures, and player-modified objects. **Depletion is per-deposit**, never per-voxel.

**Crystal spill is transfer, not minting.** Spilled crystals are the victim's invested levels; healing does not return them. **PvP loss is bounded**: 2–3 levels and corresponding crystals, dropped at the death location and claimable by anyone. Third-party snipes are a feature. Low-level victims yield low-level crystals, so farming them gains little.

---

## 13. Magic

**Spell = a bounded DAG of typed effect nodes.** Not Turing-complete.

**Loops permitted with a compile-time-known maximum.** Required, not preferred: static cost analysis, cheap authority verification, and **fixed-size Plonky2 circuits** all depend on it. `repeat N { ... }` where N is a literal or a parameter with a declared max. Cost superlinear in iterations, which is also a sink. Fuel metering as runtime backstop.

**Static cost analysis** so a player sees cost before casting and an authority verifies it cheaply.

**Mana is authority-governed** — capacity derives from race, skills, and grants, not a separate stat system.

**Every node requires a capability**, checked at compile time and cast time.

**Range is a validated IR property, not a free parameter** — capped at 25 m, or the boundary band cost reappears.

| Interface | Cast time | Cost | Precision | Fits |
|---|---|---|---|---|
| Gesture / hand-sign | Fastest | Highest | Lowest | Melee, burst |
| Incantation | Medium | Medium | Medium | Generalist |
| Magic circle | Slowest / prepared | Lowest | Highest | Ritual, siege |
| Enchantment | Offline | Amortised | High, static | Crafting |

**Spell DAGs are tradeable.** Convergence mitigated by author-bound efficiency plus per-caster drift for everyone else.

---

## 14. Progression

Race, job, skill, and title are all groups in the authority system. No separate machinery.

- **Race** — group assigned at creation. Also a genome, so playable races and simulated creatures share one representation.
- **Job** — changeable group granting job capabilities and gating quest offers.
- **Skill** — capability plus proficiency scalar, advanced by use with **diminishing returns per session**.
- **Title** — conditional group auto-granted on achievement predicate, granting scoped authority.

**Skill slots: shared pool with job grants.** Your job grants free slots for its own skills. A Smith gets Smithing free; a Warrior taking up smithing pays for it.

**Slots are tiered** — a tier-3 skill requires a tier-3 slot.

| Authority tier | T1 | T2 | T3 |
|---|---|---|---|
| Novice | 6 | 0 | 0 |
| Journeyman | 8 | 2 | 0 |
| Expert | 9 | 4 | 1 |
| Master | 10 | 5 | 2 |
| Demigod | 10 | 6 | 3 |

Sublinear growth against rising skill cost; the tiny T3 count preserves the decision at endgame.

**Respec** tiered by the skill's authority level — low-tier trivial, high-tier gated behind a challenge rather than a fee.

**Death penalty in PvE deferred** — a full life-cycle with afterlife and rebirth is under consideration.

---

## 15. Anti-cheat

| Layer | Polytope |
|---|---|
| Illegal state | **Proofs.** Provenance in-circuit. Better than industry heuristics. |
| Physics manipulation | Determinism + bisection |
| Timeline forgery | VDF + timestamped commitments |
| Input-timing cheats | **Behavioural ML on input logs** |
| Client integrity | Kernel AC, maintained networks only |
| Information cheats (ESP) | **Interest management** — the only defence |

**Never auto-ban on state anomaly.** An Elden Ring griefer injected a developer debug item into victims' inventories; the game read the *victim* as a cheater and soft-banned them. In a peer-to-peer game where players routinely write to each other's state, this is the default attack. Flag → quarantine → human review → **delayed ban waves**, so cheat developers can't iterate against instant feedback.

**Behavioural ML is nearly free.** The per-window input log collected for verification *is* the demo. Train a timing classifier on it. Deterministic replay means reviewers see exact frames.

**Review quorum:** 2 of 3 among players, devs, and ML before flagging; **dev has final say.** Server mode only.

---

## 16. Component decomposition

```
polytope-fixed        Fixed-point math, CORDIC, PRNG
polytope-sim-core     ECS sim domain, tick loop, determinism harness
polytope-voxel        Chunks, palette compression, edit ops, Merkle roots
polytope-physics      Rapier fork, chunk entities, determinism audit
polytope-schema       Schema DSL, validator, circuit-compilability checks, commitment
polytope-genome       Taxonomy flattening, validation, mutation, crossover
polytope-morphogen    Genome → skeleton → SDF → mesh → skinning → stats
polytope-anim         Gait, IK, balance                            [presentation]
polytope-ecology      Three-tier ecosystem, food graph, guide fields
polytope-material     Crystals, compatibility, crafting, conversion matrix
polytope-authority    Capability model, resolution cache, delegation, Merkle
polytope-spell        Spell IR, compilers, static cost, VM
polytope-net          Transport, windows, commitments, aggregation tree, challenges
polytope-proof        Circuit generation pipeline, Plonky2 circuits, bisection, VDF
polytope-render       Meshing, probe grid, pipeline                [presentation]
polytope-ui           Bevy UI widget layer + schema-driven editors [presentation]
polytope-server       Chunk actors, ordering, sampling, arbitration
polytope-tools        Ops tooling, schema editors, Blender bridge
```

Hard rule, CI-enforced: no presentation crate may be imported by a sim crate.

---

## 17. UI

**Bevy UI only.** No external dependency, no MPL exposure, no experimental crate.

**Known limitation, budget for it.** Layout is fine (Taffy, flexbox). Thin: rich text, scrolling containers, virtualized lists, text input, complex data-driven views. An inventory with hundreds of items and a node-graph spell editor are exactly the hard cases. **The widget layer is months of engine work, not weeks** — an explicit line item, not an assumption.

**Scope splits by what's edited, not where the pixels are:**

| Layer | Scope |
|---|---|
| Studio content tooling — designers defining taxa, materials, biomes | Engine. Separate desktop tool, doesn't ship in the client, UI tech unconstrained. |
| Player-facing schema editors — prefab authoring, genome mutation, spell composition | **Engine.** Generic schema-driven widgets: node-graph editor, property-sheet editor, voxel-prefab editor, each rendering whatever schema it's handed. |
| Title runtime UI — HUD, inventory, menus, styling | Title, built on the engine widget layer. |

The engine ships a node-graph editor that doesn't know what a spell is; the title supplies the node schema and the skin.

---

## 18. Milestones

| M | Deliverable | Est. |
|---|---|---|
| M0 | Determinism CI + deterministic net-sim harness + toolchain pinning | 3–4 mo |
| M1 | Voxel world, Surface Nets, chunk model, edit/persist, single-player. Bevy UI widget-layer foundation. Client architecture. Worldgen framework. | 7 mo |
| M2 | Rapier fork + determinism audit + chunk entities | 8–12 mo |
| M3 | Genome → mesh → gait, 3 body plans. **Schema DSL workstream.** Generic schema-driven editors. | 8 mo |
| M4 | Authority + crystal substrate + conversion matrix + item/inventory model | 5 mo |
| M5 | Spell IR/VM + two interfaces; prefab authoring, bake, socket integrity | 6 mo |
| M6 | Combat (title-defined), prediction, small-scale multiplayer. **Fun gate.** | 7 mo |
| M7 | Chunk sharding, boundary bands, transit, interest management. *Cap load-test to 200–400; verify actor co-location.* | 9 mo |
| M8 | Verification tiers, aggregation tree, VDF, escrow, circuit pipeline, behavioural ML | 7 mo |
| M9 | Ecosystem three-tier, full food web, remaining body plans | 8 mo |
| M10 | Renderer GI, tiered quality | 6 mo |
| M11 | Sieges, cities, dungeons, governance, review tooling. *City crowd-LOD load-test.* | 10 mo |
| M12 | Content, balance, hardening, launch | 12+ mo |

Serialized ~7 years; parallelized with a growing team, ~5.

**Build an internal playable at M6 even if it hosts twelve people and looks terrible.** Everything before it is infrastructure with no evidence the game is good.

---

## 19. Risk register

| ID | Risk | Severity | Mitigation |
|---|---|---|---|
| R7 | Nondeterminism found late | **Critical** | M0 dual harness, CI-enforced, before all other work |
| R8 | Genome→animation quality below acceptable | **Critical** | Prototype during M1; authored move timing |
| R23 | Combat feel fails at M6 | **Critical** | Title-defined; prototype long before M6 |
| R15 | Rapier determinism audit exceeds estimate | High | Strict-`f64`; audit, don't rewrite |
| R3 | Renderer hardware target | High | Tiered quality; cascaded sparse probe grid |
| R9 | Information cheats | High | Interest management from M7 |
| R14 | Per-instance crystal memory blowup | High | Material flyweight; per-deposit depletion |
| R16 | Sybil / eclipse on peer routing | High | Pinned replicas + reputation gating; private tier is lower trust |
| R19 | Auto-ban weaponised against victims | High | Never auto-ban on state anomaly |
| R20 | Input-timing cheats | High | Behavioural ML on input logs |
| R22 | VDF step-rate hardware variance | High | Spike before M8; per-chunk chain amortizes |
| R24 | **Bevy UI widget layer underestimated** | Medium | Explicit M1 line item |
| R25 | **Combat substrate extraction between titles 1 and 2** | Medium | Isolate title-one combat in its own crate with a clean seam |
| R17 | Player prefabs degrade client performance | Medium | Bake-time budgets |
| R13 | Crystal arbitrage | Medium | Non-1:1 conversion; bounded PvP loss |

---

## 20. Schema & circuit pipeline

### 20.1 Build-time schemas, universally

Both maintained and private networks use **pre-built schemas**. Players choose from a published set; they never author one at runtime. Schema changes happen only during maintenance windows, applied with a client patch. Open-source tooling lets third parties generate schemas offline.

This means **generated circuits with unbounded schemas** — no artificial ceiling on property counts, node types, or gene keys, and no witness-mode complexity. The engine has one mode.

### 20.2 The pipeline

```
schema definition (title-authored, or third-party via open tooling)
      ↓  validate circuit-compilability (§20.4)
      ↓  emit Plonky2 circuits
      ↓  compute circuit_version = hash(circuits)
schema artifact + circuits, shipped in client and server binaries
      ↓
session negotiation: client and server must agree on circuit_version
```

Reusable across titles: a title supplies a schema, the pipeline produces a deployable circuit set with no per-title circuit engineering.

### 20.3 Circuit retention defines challenge validity

A challenge must verify against the circuit in force when the disputed action occurred. Therefore:

- The server retains every circuit version for a defined window.
- **Challenge validity window = circuit retention window.** A challenge raised after the relevant circuit is retired is not a valid challenge, and is rejected as such.
- The window must exceed the 24 h client input-log retention with margin. **Propose 7 days.**
- Retention also covers rollback: a bad schema patch needs old circuits to revert to.

This is player-visible policy, not just an ops detail — publish the window.

### 20.4 The schema DSL must be circuit-compilable by construction

A construct that cannot be arithmetized into a fixed-size circuit must not be expressible. Rules:

- All value ranges declared with known bit-widths. No unbounded integers, no floats.
- All collections have declared maxima. A compatibility matrix is `N × N` with N declared.
- No unbounded iteration. Loops bounded by a compile-time constant, matching the spell IR rule.
- No recursion, or recursion with a declared depth cap.
- Functions are total and deterministic.
- Fixed-point only.

If the DSL enforces these, every valid schema compiles and the validator is a structural check rather than a proof attempt. If it doesn't, you discover at M8 that a title's schema can't be verified, years after freezing the format. **This is the single most important thing for the M3 schema workstream.**

### 20.5 What is in-circuit

| Circuit | Schema-dependent? |
|---|---|
| Movement bounds | No |
| Crystal conservation | No |
| Authority check | No |
| Item provenance | No |
| Craft resolution | **Yes** |
| Spell cost | **Yes** |
| Stat derivation | **Keep out of circuit** — commit the genome hash, derive off-circuit, resolve disputes by bisection |

---

## 21. Not yet specified

**Engine scope, owned by the engine team:**

| Gap | Blocks |
|---|---|
| Toolchain pinning + determinism lint rules | **M0** |
| Client architecture — ECS layout, sim/presentation boundary, frame pipeline | M1 |
| Worldgen framework — algorithms and hooks, not biome content | M1 |
| Persistence technology choice | M1 |
| Bevy UI widget layer | M1 |
| Schema DSL, validator, compilability rules | M3 |
| Generic schema-driven editors | M3 |
| Item & inventory model | M4 |
| Audio | Late |

**Title scope, correctly deferred:** combat model, gene content, material vocabulary content, spell node content, biome content, quest and NPC systems, reference schema.

**Cross-cutting caveat.** The combat *model* is title content, but the engine constraints it depends on are not — authored move durations (§10), the 25 m interaction cap, hit-registration reconciliation windows, and stamina plumbing through the authority system. Title one defines the substrate; extraction to the engine happens before title two. Keep title-one combat in its own crate with a clean seam so the extraction is a lift, not archaeology.

---

## 22. M0 kickoff

Concrete first work. Nothing here depends on an unresolved decision.

**Week 1–2 — repo and toolchain**

1. Cargo workspace with the §16 crate skeleton; empty crates with correct dependency edges.
2. `rust-toolchain.toml` pinning an exact version. Pin it; don't float.
3. Codegen policy documented and applied: no fast-math, no `target-feature=+fma` on sim crates, strict IEEE.
4. CI matrix: x86-64 Linux, x86-64 Windows, aarch64 macOS.

**Week 2–6 — determinism lint**

5. A lint job denying, in sim crates: `f32`/`f64` outside declared boundaries, `mul_add`, `HashMap`/`HashSet` iteration, `std::f64::consts`-based transcendental calls, and any dependency edge from sim to presentation.
6. Dependency audit for `mul_add` and libm use in transitive deps.

**Week 4–12 — `polytope-fixed`**

7. `Fx` (i64 Q32.32), `FxSmall` (i32 Q16.16), `FxAng` (i32 wrap). `i128` intermediates for multiply.
8. CORDIC/LUT `sin`, `cos`, `atan2`, `exp`, `ln`. Property tests against reference values; bit-identical across the CI matrix.
9. Counter-based PRNG (ChaCha8 or PCG) with the `hash(world_seed, tick, entity_id, purpose)` seeding convention.

**Week 8–16 — replay harness**

10. State hashing over the sim world; input log capture; replay driver.
11. A trivial deterministic sim — a few hundred bouncing bodies — used purely as the harness's subject.
12. CI gate: replay produces bit-identical per-tick hashes on all three platforms. **This gate never goes red without stopping other work.**

**Week 12–16 — network sim harness**

13. Turmoil-based: virtual time, seeded RNG, in-memory sockets.
14. Fault injection: loss, latency, partition, reordering.
15. Same replay gate applied to a two-node exchange.

**Exit criteria for M0.** Three-platform bit-identical replay green in CI, fixed-point library property-tested, network sim harness injecting faults deterministically. Nothing else. Resist adding voxels.

**In parallel, not blocking:** start the genome→mesh→gait prototype (R8) and combat feel prototyping (R23). Both are taste-and-iteration risks that can't be compressed later, and both are years from their milestones. Starting them now buys attempts.
