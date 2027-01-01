# Polytope — Collaborator Roadmap and Handoff

Status as of 2026-12-27, `master` = `4fc73e3`. This is the entry point for any team picking
up Polytope work. It says where the project is, how to work in it, and what is left,
broken into work packages that independent teams can take without asking anyone.

| Document | Contents |
|---|---|
| **This file** | Purpose, glossary, architecture and invariants, status board, workflow, team plan, dependency graph, open questions, risks |
| [`roadmap/m1-remaining.md`](roadmap/m1-remaining.md) | Every remaining M1 task as a work package, plus the queued hardening tickets |
| [`roadmap/later-milestones.md`](roadmap/later-milestones.md) | Work packages for M2–M12 |
| [`roadmap/vivarium-contract.md`](roadmap/vivarium-contract.md) | What Polytope takes from the Vivarium creature prototype, and the boundary rules |
| [`TEAM_PROMPTS.md`](TEAM_PROMPTS.md) | Copy-paste prompts to stand up the agent teams (orchestrator, senior and junior developers, testers, QC) and their first packages |

---

## 1. Purpose and how to use this document

**Purpose.** Several teams working in parallel need one shared map: which milestone is
current, which tasks are done, which are open, what each open task has to deliver, and
which files each team owns so they don't collide.

**Authority order.** When documents disagree, this order decides:

1. The current milestone kit in `.claude/` (`CLAUDE.md`, `SPEC.md`, `PLAN.md`,
   `VERIFICATION.md`) wins for **current** (M1) work. `.claude/PROJECT.md` §6 says so.
2. The engine specification v1.0,
   [`.claude/polytope-spec-v1.0.md`](../.claude/polytope-spec-v1.0.md), is the
   **destination**. In this roadmap it is cited as **spec §N**. M1 kit documents are cited
   as **SPEC.md §N**, **PLAN.md Xn**, **VERIFICATION.md §N**.
3. The M0 kit archived in `claude.m0/` still applies in full to every sim crate
   (`.claude/CLAUDE.md`, first lines).
4. This roadmap is a plan, not a spec. If it contradicts any of the above, the above
   wins and the contradiction is a bug in this file. Anything here not taken from the
   spec or the kit is marked **proposal**.

**How to use it.**

- Pick a work package (WP) from `roadmap/m1-remaining.md` or, once its milestone opens,
  from `roadmap/later-milestones.md`. Check its **Depends on** row against the status
  board (§3) and its **Owns** row against the workstream table (§6).
- Read the spec sections and kit sections it cites **before** writing code.
- Follow the workflow in §4. A WP is done when its acceptance criteria are met **and** an
  independent verifier has reported PASS on the branch.
- **Later milestones are not open.** `.claude/PROJECT.md` §5 lists what must not be built
  during M1. The M2+ packages are here so teams can plan, prototype outside `master`, and
  write the next milestone's kit. Don't merge M2+ code into `master` before M1 signs off.
  The one exception the spec makes is for taste-risk prototypes (spec §22: "start the
  genome→mesh→gait prototype (R8) and combat feel prototyping (R23)"), which run in
  separate repos.

### 1.1 Glossary

| Term | Meaning |
|---|---|
| **Voxel** | 1 m cube: `{ material: MaterialId (u16), density: u8 }`. Density 0 = empty, 255 = solid, surface at 128. Material 0 = empty and forces density 0 (SPEC.md §6.1). |
| **Section** | 32 m cube, 32³ voxels. The unit of storage, compression, meshing and hashing. Never call it a "chunk". |
| **Chunk** | 1024 m cube, 32³ sections. The unit of sharding, consistency, simulation and authority (spec §3, SPEC.md §4–5). Vertical range −512 m to +512 m from the datum. |
| **Region** | Presentation-only LOD grouping for distant rendering. |
| **Descriptor** | `ChunkDescriptor { id, gen_origin, gen_seed, stack, params, blend profile }`. Immutable once a chunk exists. Worldgen reads the descriptor, never chunk coordinates (SPEC.md §7.4). |
| **Stack** | A worldgen pipeline: base density stage, modifier stages, quantization. Fixed octave counts. |
| **Canonical form** | The single byte encoding of a section's voxels: palette ordered by first occurrence in x-then-z-then-y scan order, unused entries removed, minimum bit width, uniform sections always uniform (SPEC.md §6.3). The only thing ever hashed or saved. |
| **Working encoding** | Whatever in-memory palette a section has after a sequence of writes. Never hashed or persisted. |
| **Leaf / root** | BLAKE3 hashes. Section leaf = hash of the canonical section; deposit leaf = hash(deposit id, remaining). Voxel branch = sparse Merkle tree of fixed depth 15 over the section index. Chunk subtree = entity + voxel + deposit branches. World root = root over chunk subtrees (SPEC.md §6.4). |
| **Generated default** | An unedited section is not stored. Its leaf is the hash of `worldgen(descriptor, index)`, computed on demand and cached (SPEC.md §6.5). |
| **Delta log** | Append-only per-chunk log of applied edits. Snapshots plus compaction (SPEC.md §10). |
| **Gate** | A cross-platform CI job that compares hashes produced on x86-64 Linux, x86-64 Windows and aarch64 macOS. M1 has five: M0 fixed-point replay, M0 strict-`f64` replay, worldgen, save/load, edit-replay. **A red gate stops all other work.** |
| **Golden** | Checked-in reference hashes (`crates/polytope-worldtool/golden/roots.txt`, `save.txt`, `edit_replay.txt`). Regenerated only by the documented procedure (§4.6). |
| **Crate class** | Every crate is one of sim / determinism-relevant / boundary / presentation / tooling. Declared in `xtask/src/lint.rs` `CRATE_CLASSES` and enforced by the lint. |
| **Bridge** | `polytope-bridge`, the only crate allowed to depend on both sim and presentation crates. Owns the 30 Hz sim thread and the channels. |
| **Scaffold** | The F3 kinematic player controller in `crates/polytope-sim-core/src/player/`. Thrown away and replaced at M2. |
| **Verifier** | An independent agent or person who tests a branch before merge and reports PASS / PASS WITH FINDINGS / FAIL (§4.4). |

---

## 2. Architecture overview

### 2.1 Shape

Clients simulate; the server orders and samples (spec §1 pillar 4: "The server arbitrates
and samples; it does not run the world"). Every client runs the whole sim locally and must
reach the same bits as every other client, so determinism carries the design. The sim
world lives in Polytope's own storage (`polytope-sim-core`), **not** in Bevy. Bevy is a
guest that hosts presentation (SPEC.md §11.1).

```
 sim thread (polytope-bridge, fixed 30 Hz)          main thread (polytope-client, Bevy)
 ┌──────────────────────────────────────┐ InputCommand ┌─────────────────────────────────┐
 │ sim-core World: entities, terrain,   │◄─────────────│ input capture, f32 targeting    │
 │ player scaffold, edits, deposits     │              │ ray → integer VoxelCoord        │
 │ voxel: sections, canonical, Merkle   │  TickOutput  │ mesh (polytope-mesh) dirty      │
 │ worldgen: f(descriptor, index)       │─────────────►│ sections, LOD regions, interp   │
 │ worldtool Persister → store (redb)   │ Arc<[u8]>    │ entities, render, UI            │
 └──────────────────────────────────────┘ canonical    └─────────────────────────────────┘
```

`TickOutput` (`crates/polytope-bridge/src/sim.rs`) carries: tick, world root,
rejections, dirty sections as canonical bytes, the remesh set (changed sections plus
border-reading neighbours), the exact applied `TickInput` bytes (for recording), entity
snapshots, and a coalesced count.

### 2.2 Invariants

The M0 eight (`claude.m0/CLAUDE.md`):

1. No `f32`/`f64` in fixed-point sim crates. Floats only where the lint's policy
   overrides allow strict `f64` (`polytope-f64`, testsim `strict_f64`, worldgen
   `noise/` and `density/`, sim-core `player/`), and there only the M0 permitted
   operation set.
2. No `mul_add`, anywhere in sim code or its dependencies.
3. No platform libm. Fixed-point transcendentals from `polytope-fixed`, `f64` ones from
   `polytope-f64`. `sqrt` is the only intrinsic allowed.
4. No `HashMap`/`HashSet` iteration. `BTreeMap`, `BTreeSet`, sorted `Vec`.
5. No unordered parallel reduction.
6. No wrapping arithmetic in `Fx` (saturating default; `FxAng` wrap is the intended
   exception).
7. Entity iteration by stable sorted ID.
8. All randomness counter-derived: `hash(world_seed, tick, entity_id, purpose)`. Two
   paths in `polytope-rng`: **Provable** (Poseidon/Goldilocks) and **Bulk** (splitmix64).

M1 adds (`.claude/CLAUDE.md`):

9. Sim state never lives in Bevy's ECS. Components hold copies only.
10. Hash and persist canonical form only.
11. Edits enter the sim only through the input log, as integer coordinates.
12. Collision derives from the voxel field, never the render mesh.
13. Worldgen is sim code. No third-party noise crates.
14. Worldgen is `f(descriptor, section_index)`. Descriptors are immutable.
15. "Chunk" means 1024 m. The 32 m unit is a section.
16. No serde derives on anything hashed or persisted. Hand-written, versioned encoding.

Spec-level rules every later milestone inherits (spec §2 table): physics, collision and
rigid bodies in strict `f64`; provable (Tier 3) claims in `Fx` Q32.32; `FxSmall` Q16.16
"for stats and gene values"; `FxAng` for angles; presentation `f32`, "never
authoritative". Plus: "No unordered parallel reduction. Deterministic partition, fixed
merge order", and "presentation crates may never be imported by sim crates".

### 2.3 Crate map

Classes are taken from `xtask/src/lint.rs` `CRATE_CLASSES`, which is authoritative.

| Crate | Class | Contents | Notes |
|---|---|---|---|
| `polytope-fixed` | sim | `Fx`, `FxSmall`, `FxAng`, CORDIC/LUT transcendentals | Empty dependency set |
| `polytope-field` | sim | Goldilocks field, Poseidon | Empty dependency set; checked against Plonky2 by the excluded `polytope-field-tests` |
| `polytope-f64` | sim (strict-f64 policy) | Strict-`f64` transcendentals | |
| `polytope-rng` | sim | Counter-based RNG, Provable/Bulk | |
| `polytope-hash-derive` | sim | Canonical hashing derive macro | |
| `polytope-sim-core` | sim | World, entities, tick loop, tree hash, terrain, edits (`edit.rs`), player scaffold (`player/`, strict f64) | |
| `polytope-voxel` | sim | Voxel, section storage, canonical form, voxel/deposit branches | Vocabulary lint applies |
| `polytope-worldgen` | sim | OpenSimplex2, periodic noise, stacks, descriptors, density pipeline, deposits, initial layout (`layout.rs`) | `noise/` and `density/` strict f64 |
| `polytope-testsim` | sim | M0 toy sim, record/replay, fuzz | M0 gates |
| `polytope-worldtool` | sim (std) | `gen`/`gate`/`verify`/`save-gate`/`save-verify` CLI, `Persister` (two-slot snapshots, head record, delta log), save gate | Gate artifacts. The bridge depends on it for persistence. |
| `polytope-netsim` | determinism-relevant | Turmoil-wrapped network harness | Audit deferral D1 |
| `polytope-store` | determinism-relevant | Record encoding (`record.rs`), `ChunkStore` trait, redb + in-memory backends | Holds opaque bytes |
| `polytope-bridge` | boundary | Sim thread, channels, `VoxelView`, `present/` adapters (f32, determinism-relevant policy) | Only sim↔presentation crossing |
| `polytope-mesh` | presentation | Surface Nets (`nets.rs`), LOD (`lod.rs`), skirts | Vocabulary lint applies |
| `polytope-ui` | presentation | Widget layer | **Stub** (7 lines) until phase G |
| `polytope-client` | presentation | Bevy 0.19.1 app | |
| `polytope-benches` | tooling | Benchmarks, timing reports | |
| `xtask` | tooling | `lint-determinism`, `lint-vocabulary`, `preflight`, `crossplat-verify`, `fingerprint` | |

Spec §16 names crates the repo doesn't have yet (`physics`, `schema`, `genome`,
`morphogen`, `anim`, `ecology`, `material`, `authority`, `spell`, `net`, `proof`,
`render`, `server`, `tools`). The later-milestone packages say where each one comes in
and what class it should get. Every new crate **must** be added to `CRATE_CLASSES` in
the same commit, or the lint fails.

### 2.4 The determinism lint (`cargo xtask lint-determinism`)

Three checks, all of which fail the build (`xtask/src/lint.rs`, `xtask/src/lint/`):

1. **Source rules**: every `.rs` file in sim, determinism-relevant and boundary crates is
   parsed with `syn` and checked for floats, `mul_add`, libm, hash iteration, wall
   clock, global RNG, unordered reduction, serde derives, and non-permitted `f64` ops,
   per file policy (`POLICY_OVERRIDES`). Fixtures in `xtask/fixtures/` give each rule a
   positive and a negative case.
2. **Layering**: every crate has a class; the declared dependency graph is checked; no
   sim crate reaches presentation; only the bridge reaches both; presentation crates
   (`bevy`, `wgpu`, `winit`, `egui`, …) and third-party noise crates are forbidden
   outside presentation, directly or transitively.
3. **Dependency audit**: the normal-dependency closure of every sim crate is scanned for
   `mul_add` and libm. Open deferrals (`DEFERRALS`) print on every run.

`cargo xtask lint-vocabulary` rejects `chunk` in identifiers in `polytope-mesh` and
`polytope-voxel`. `cargo xtask preflight` checks the toolchain, that `RUSTFLAGS` and
`CARGO_ENCODED_RUSTFLAGS` are unset, that `.cargo/config.toml` has no `[build]` section,
that the host triple has a pinned `target-cpu`, and that `Cargo.lock` is used.

**Never add `#[allow]` or a lint exemption to make code pass.** If a rule seems wrong,
it is a spec question (§7).

### 2.5 Traps (read before your first commit)

- **Palette order.** Two identical sections built by different write orders must hash the
  same. Always canonicalize before hashing. Test with shuffled write orders.
- **Uniform collapse.** A one-entry palette is a uniform section. Always.
- **Don't store generated sections.** Unedited means not stored; the leaf is the
  generated hash. Storing them makes saves bigger and breaks procedural-base + delta.
- **Periodic seam.** Horizontal noise wraps at the world period (4096 m for the initial
  4×4 layout). Test the wrap seam on purpose.
- **Bevy `Time`.** Never drives the sim. The bridge has its own injected 30 Hz clock.
- **`f32` in input.** Raycasts are `f32`; the `InputCommand` carries integer voxel
  coordinates only.
- **Rayon.** Fine in `polytope-mesh`/client. Forbidden anywhere a sim crate can reach.
- **redb iteration.** Rebuild sim state in declared key order only, never store
  iteration order.
- **Golden churn.** Never regenerate goldens to turn a gate green. Platforms
  disagreeing is a determinism bug.
- **Toolchain/Bevy bumps.** Rust is pinned at 1.95.0 (`rust-toolchain.toml`); Bevy at
  `=0.19.1` (Bevy 0.20 needs rustc 1.97.1). A toolchain bump is a determinism event and
  needs full cross-platform verification. Procedures: `README.md` "Toolchain upgrades"
  and "Bevy pin".
- **Scaffold growth.** The kinematic controller must stay around 400 lines
  (`player/mod.rs` is 309 on master). Don't grow it into physics.
- **Presentation stays dumb.** If a widget or mesher needs a sim rule, the bridge hands
  it the answer.
- **Release vs debug.** Overflow behaviour differs; run the suite in both profiles.

---

## 3. Status board

### 3.1 Milestones (spec §18)

| M | Deliverable (spec §18) | Est. | State |
|---|---|---|---|
| M0 | Determinism CI, deterministic net-sim harness, toolchain pinning | 3–4 mo | **Engineering complete; not signed off.** `M0-COMPLETION.md`: 0 of 18 exit lines tickable, mainly because CI had never run on GitHub. A remote now exists, but `origin/master` is at `e60b619` (M0 phase D) and 92 local commits are unpushed. Sign-off waits for the first CI run (WP M1-CI). |
| **M1** | Voxel world, Surface Nets, chunk model, edit/persist, single-player, Bevy UI widget-layer foundation, client architecture, worldgen framework | 7 mo | **In progress.** Phases A–D done; E/F mostly done; G and H not started. See §3.2. |
| M2 | Rapier fork + determinism audit + chunk entities | 8–12 mo | **Kit approved 2027-01-01** (`docs/m2/`). Phases A and C started on branches; nothing merges to `master` before M1 sign-off |
| M3 | Genome → mesh → gait, 3 body plans; schema DSL workstream; generic schema-driven editors | 8 mo | Not started. Gated by the Vivarium decision (Vivarium is in progress, see `roadmap/vivarium-contract.md`). |
| M4 | Authority + crystal substrate + conversion matrix + item/inventory model | 5 mo | Not started |
| M5 | Spell IR/VM + two interfaces; prefab authoring, bake, socket integrity | 6 mo | Not started |
| M6 | Combat (title-defined), prediction, small-scale multiplayer — **fun gate** | 7 mo | Not started. The combat-feel prototype (R23) should start now, outside the repo. |
| M7 | Chunk sharding, boundary bands, transit, interest management; cap load test 200–400 | 9 mo | Not started |
| M8 | Verification tiers, aggregation tree, VDF, escrow, circuit pipeline, behavioural ML | 7 mo | Not started. VDF step-rate spike (R22) needed before M8 commits. |
| M9 | Three-tier ecosystem, full food web, remaining body plans | 8 mo | Not started |
| M10 | Renderer GI, tiered quality | 6 mo | Not started |
| M11 | Sieges, cities, dungeons, governance, review tooling; city crowd-LOD load test | 10 mo | Not started |
| M12 | Content, balance, hardening, launch | 12+ mo | Not started |

### 3.2 M1 tasks (`.claude/PLAN.md`)

"Done" = merged to `master` after verification. CI does run on GitHub now, and
**`master` is red there**: `macos-15 / release` fails its `Test` step (run
[52053552351](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52053552351)).
The one failing test is a real-time one, `streaming_does_not_slow_the_sim`, not a
determinism check (ticket H-MACOS-LAG). The gate jobs need every leg, so they are skipped and **have never compared the three
platforms**; the gates below stay locally verified only until that leg is fixed (WP
M1-CI). Linux and Windows pass in both profiles, macOS in debug.

A one-off run on `macos-15` (arm64, [52115798727](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52115798727))
did reproduce `golden/roots.txt` and `golden/save.txt` exactly, and 200 seeds of `worldtool
fuzz` with the same totals as Linux. So all three platforms agree on worldgen and on the
save session today; what is missing is the gate that keeps it so.

| Task | Title | State | Evidence (commit on master unless noted) |
|---|---|---|---|
| A1 | Crate skeleton | Done | `62a7085` |
| A2 | Lint extensions | Done | `62a7085`; `ad63a81` (whole-component policy matching) |
| A3 | Bevy pin | Done | `ba01f6c`, merge `f3abefa` (Bevy `=0.19.1`) |
| A4 | Vocabulary sweep | Done | `dc8b2e2`, `23247f0`, merge `f7c4294` |
| B1 | Voxel and section types | Done | `848fe87`, merge `a89ab93` |
| B2 | Canonical form | Done | `b120f41`, merge `b97849d`; incremental bytes `34e3e9c` |
| B3 | Section hashing, voxel branch | Done | `efa9f19`, merge `79d92fb` |
| B4 | Chunk subtree integration | Done | `79878d7`, merge `b1ef4b6` |
| B5 | Edit operations | Done | `14e1cb3`, merge `d4e5d58`; follow-up `fa954c2` |
| C1 | OpenSimplex2 strict f64 | Done | `dd9bb61`, merge `47ffa21` |
| C2 | Periodic sampling | Done | `690284b`, merge `3a95b3f` |
| C3 | Fractal stacks | Done | `54999d5`, merge `546db2d`; bounds `c22756d` |
| C4 | Descriptors, density pipeline | Done | `9c54fad`, merge `b971988` |
| C5 | Reference stages | Done | `57f7123`, merge `43c74d1`; follow-up `bd0cd06` |
| C6 | Deposits | Done | `2c16ceb`, merge `2ae5eab`; follow-up `8a9ead0` |
| C7 | Generated-default hashing | Done | `ed1cc7e`, merge `2869eeb` |
| C8 | Worldgen gate | Done (local); CI-unverified | `bc8c493`, merge `285542b`. Gaps queued as ticket H-C8. |
| D1 | Canonical encoding | Done | `56b8568`, merge `6e3e7fe` |
| D2 | `ChunkStore` + redb | Done | `0d864cb`, merge `7f04f62` |
| D3 | Delta log, snapshots, compaction | Done | `b124878`, merge `538d6f3` |
| D4 | Crash safety | Done | `17b0b3e` (two slots, head record, checksum), merge `79adfb5`; follow-up `6e60e2b` (delta roots, head last-commit) |
| D5 | Save/load gate | Done (local); CI-unverified | `1724ea3`, merge `4fc73e3`. Findings queued (H-D5-*). |
| E1 | Resolution-agnostic Surface Nets | Done | `fcf2b3d`, `50f304a`, merge `34eeabc` |
| E2 | Section meshing with borders | Done | `c752c6e`, merge `a1052b9` |
| E3 | LOD 0–5 with skirts | Done | `a77cbd6`, `d08a91f`, merge `c528385` |
| E4 | Remesh-on-edit | **Written, not merged, not verified** | Branch `feat/e4-remesh-on-edit` (also H-F2, H-LOD, H-E3-HOLE). Its developer was cut off before reporting; needs a tester and CI |
| E5 | Meshing budget | **PASS WITH FINDINGS**, on `m1/complete` | LOD 0 median 0.24-0.36 ms on GitHub's three platforms (budget < 1 ms). Its flap snapping opened LOD holes; the fix is on `feat/e4-remesh-on-edit`, not merged |
| F1 | Bridge | Done | `3895096`, merge `685b483`; hardening `58716ee` |
| F2 | Bevy client | Done | `2b9d89e`, merge `e23f8c6`. Known gaps: no section unloading, flat shading (ticket H-F2). |
| F3 | Kinematic scaffold | Done | `617c323`, merge `fdac843`; worker-thread streaming, parallel cold start |
| F4 | Targeting and edits | **PASS WITH FINDINGS**, on `m1/complete` | Findings fixed there, except the scaffold's size: `player/mod.rs` is 441 lines against ~400 (H-SCAFFOLD). Placed blocks and pits are still hard to see (H-F4-VIS) |
| F5 | Client save/load | **In review** | Branch `feat/f5-client-save`: `--save DIR` on the client, the save on the sim thread (`crates/polytope-bridge/src/save.rs`), commands for the G7 menu (`crates/polytope-client/src/save.rs`). Kill test through the bridge |
| F6 | Edit-replay gate | **In review** | Branch `feat/f6-edit-replay`: `worldtool replay`, client `--record`, the CI job `edit-replay-gate`. The reference session is **scripted**, not recorded from play; its golden was made on Linux, not on the Windows reference platform. Seen rejecting a broken build: throwaway branch `ci/f6-broken-build`, whose `FillBox` misses a plane on Windows only (run [52178088770](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52178088770)); the gate named tick 573, section (16, 15, 18) and Windows against macOS and Linux, which both equalled the golden. Open: `--record` has not been tried in a running client, and no person has recorded a session |
| G1 | Scroll container | **In review** | `5e4b9fe` on `feat/g7-debug-overlay` |
| G2 | Virtualized list and grid | **In review** | `521b025`, same branch. Entity count checked at 10,000 items; a headless frame costs the same as with 10 (4.8 ms and 4.7 ms). 60 fps with rendering on the medium tier is not measured (H1) |
| G3 | Text input | **In review** | `23a5de5`, same branch. IME tested with the messages of a Japanese composition; PLAN.md asks for a real one on one platform, by a person |
| G4 | Rich text | **In review** | `409b49b`, same branch |
| G5 | Focus and navigation | **In review** | `accb853`, same branch. A test screen works by keyboard alone and by gamepad alone; the M1 screens themselves are G7 |
| G6 | Theming | **In review** | `1302222`, same branch, with `cargo xtask lint-ui-colours` in CI |
| G7 | M1 screens | **In review** | Debug overlay (F3) `1187f35`. `feat/g7-screens`: the material picker (M, or the gamepad's north button; it sets the same selection as the keys 1–9) and the save menu (F2, or start). Tests work both by keyboard alone and by gamepad alone, and check that the game gets no input meanwhile. The save menu lists the worlds in `saves/` and sends F5's commands, so the branch contains `feat/f5-client-save` at `b2d87b3` |
| H1 | Budgets | **In review**, on `m1/complete` | `polytope-benches --bin budgets`, three-platform numbers in `BENCHMARKS.md`. One miss: rehash of a dense section, about 0.5 ms against 0.2 ms. 60 fps, full memory and windowed cold start need a GPU machine |
| H2 | Long-run soak (world) | **In review** | Branch `feat/f6-edit-replay`: `worldtool soak` and the nightly `world-soak` job. **Deviation, needs the owner's approval:** an edit addresses one chunk (Q8), so the 25 chunks are 25 separate worlds and nobody walks from one into the next. The two weeks of green nights start when it is on `master` |
| H3 | Fuzz (edits, canonical form) | **In review** | `feat/h3-world-fuzz`: `worldtool fuzz` and the nightly `world-fuzz` job. "Running" starts when it is on `master` |
| — | Push + CI green on all platforms | **`master` green**; `m1/complete` not yet | `master` run 52148372932: all 12 jobs. `m1/complete` run 52186906504: every test leg passed except macOS release, cancelled for lack of a runner, so its gates, the new edit-replay gate included, were skipped |
| — | VERIFICATION.md sign-off | Not started | WP M1-SIGNOFF |

### 3.3 Handoff to Vinayak, 2026-12-28

**The M1 code is mostly written, but M1 is not complete.** Everything below except E4 is
on `m1/complete`, in one pull request to `master`. **Please review it, but don't merge
it before the three checks under "Before merging".** F5 writes players' saves, and nobody
but its author has tested it.

#### What is on `m1/complete`

| Item | What it adds | Independent test |
|---|---|---|
| E5 | Your meshing budget branch, rebased. The timing test now asserts a loose limit, not the budget itself | Pass with findings |
| F4 | Your targeting branch, rebased. HUD moved clear of the debug overlay; tests added for six edit rules; `--spawn` outside the chunk is refused | Pass with findings, before these fixes |
| F5 | `--save DIR`, a commit every second, a checkpoint every 5 minutes, clear refusals of bad saves | **None** |
| F6 | `worldtool replay`, client `--record`, the `edit-replay-gate` CI job | **None** |
| H2 | `worldtool soak` and the nightly `world-soak` job | **None** |
| G7 | Material picker (M) and save menu (F2), by keyboard or gamepad | **None** |
| H1 | A report of the SPEC.md §15 budgets on three platforms, in `BENCHMARKS.md` | **None** |

Your original `feat/e5-mesh-budget` and `feat/f4-targeting` are unchanged. The rebase
conflicts were in one test comment, client `main.rs` and `world.rs`; both sides were kept,
and the tester confirmed that no line of yours was lost.

**E4 is separate**, on `feat/e4-remesh-on-edit`, with section unloading (H-F2), the 1 km
distant view (H-LOD) and a fix for most of the terrain gaps that E5's flap snapping opened
(H-E3-HOLE). It merges cleanly, but it is untested, and its developer was cut off before
reporting.

#### Before merging

1. **Every CI job green on the pull request.** The last finished run
   ([52186906504](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52186906504))
   passed every test job except macOS release, which never got a machine, so all the gates
   were skipped. Check `edit-replay gate` above all: its golden was made on Linux, and
   **Windows has not yet been shown to match it**.
2. **An independent test of F5, F6, H2, G7 and H1** (§4.4), F5 first.
3. **A run in a real window.** The menus, the picker, saving from the menu and `--record`
   have only been tested without one.

#### What we need from you

| # | Question or action |
|---|---|
| Q8 | How should an edit address more than one chunk? F6 uses today's one-chunk coordinates, so a different answer means a new log version and a new golden |
| Q17, Q18 | Confirm how saves work: a commit every second, and a save is a directory (§7) |
| H2 | SPEC asks for 25 chunks. The soak uses 25 separate worlds, because an edit addresses one chunk. **Accepted for M1 2027-01-01**; M2 C4 walks 25 chunks of one world |
| F6 golden | **Accepted for M1 2027-01-01** (CI shows all three platforms match); M2 C4 regenerates it on Windows (D-15) |
| GitHub | Add `edit-replay gate` to the required checks on `master`. Until then it does not block a merge |

Q10 is answered: the sim measures reach from the voxel holding the eyes (feet + 1.6 m), and
the client does not filter. Q1–Q7, Q9, Q12, Q13 and Q16 still need your sign-off for M1.

#### Known problems

- **Missed budget:** rehashing a dense section takes about 0.5 ms against 0.2 ms. None of the
  398 generated sections sampled was dense.
- **Memory:** by calculation, whole-chunk meshes need about 762 MiB of RAM and as much again
  on the GPU. Measure this first on a real machine; the limit is 1.5 GB.
- **The replay gate has blind spots:** it catches a missed `FillBox` plane and a one-ulp change
  in gravity, but not a reversed `FillBox` scan order or a one-ulp change in step height.
- **Placed blocks and pits still look too small** (H-F4-VIS), and `player/mod.rs` is 441 lines
  against about 400.
- **Never merge `ci/f6-broken-build`.** It is broken on purpose, as proof that the gate rejects a
  bad build
  ([run 52178088770](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52178088770):
  tick 573, section (16, 15, 18)).

#### Then, to finish M1

Test and merge E4, write `M1-COMPLETION.md`, and get the sign-offs in VERIFICATION.md §3. The
rest takes time or people: two weeks of green nightly runs, 10 green merges in a row,
60 fps on a real graphics card, and typing with a real non-Latin input method.

---

## 4. Workflow for collaborators

### 4.1 Branching and worktrees

- `master` is always green. No direct commits to it except merges.
- One branch per work package: `feat/<wp-id>-<slug>` (for example `feat/f5-client-save`),
  `fix/<ticket-id>-<slug>` for hardening tickets, `docs/<slug>` for docs.
- Use a separate git worktree per branch so teams and agents never share a working
  tree: `git worktree add ../wt-<slug> -b feat/<wp>-<slug> master`.
- Keep branches short (days, not weeks). Merge `master` into your branch; don't rebase
  shared branches.
- Commit messages: `M1 <task>: <what>`, `M1 follow-up: <findings closed>`, matching the
  existing history. Say "section" and "chunk" correctly.
- Never commit `.claude/*.json`, `.claude/settings*.json` or conversation logs. They
  stay untracked.
- Until now the policy has been "no push before M1 ends". WP M1-CI changes that: once
  the remote is set up and CI is green, `master` is pushed after each merge so the
  "10 consecutive green merges" counter can start.

### 4.2 Commands

```bash
cargo xtask preflight                         # first, on any new machine
cargo test --workspace --locked               # debug
cargo test --workspace --locked --release     # release: some gate tests only run here
cargo xtask lint-determinism
cargo xtask lint-vocabulary
cargo xtask lint-ui-colours
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run -p polytope-client --release -- --seed 42
cargo run --release --locked -p polytope-worldtool -- gate --out-dir <dir>
cargo run --release --locked -p polytope-worldtool -- verify --dir <parent> --expect-platforms 2
cargo run --release --locked -p polytope-worldtool -- save-gate --out-dir <dir>
cargo run --release --locked -p polytope-worldtool -- save-verify --dir <parent> --expect-platforms 2
cargo run --release --locked -p polytope-worldtool -- replay --log crates/polytope-worldtool/golden/edit_replay.log --out <dir>/edit-replay.trace
cargo run --release --locked -p polytope-worldtool -- replay --verify --dir <parent> --expect-platforms 2 --golden
```

One command listed in `.claude/CLAUDE.md` is not there: `xtask crossplat-verify` for
worldgen and edit-replay. It compares the M0 testsim traces; worldgen uses `worldtool
verify`, edit-replay `worldtool replay --verify`. `worldtool sections` takes the save to read as well:
`sections --save save.ptsave --chunk 0 --dump`.

### 4.3 Definition of done (every WP)

1. The PLAN.md acceptance criterion (or the WP's own, for later milestones) is met and
   shown by a test or a recorded measurement.
2. `cargo test --workspace --locked` passes in **debug and release**.
3. `lint-determinism`, `lint-vocabulary`, `preflight`, `fmt`, `clippy -D warnings` pass.
4. No gate's golden changed, or, if it changed on purpose, it was regenerated by §4.6 and
   the commit says why.
5. New crates are in `CRATE_CLASSES` with the right class; new strict-f64 directories are
   in `POLICY_OVERRIDES`; new dependency edges are declared.
6. Module docs give the crate's class, cite the SPEC sections they implement, and record
   any "SPEC silent; this decision" choice. Every such choice also goes into §7 of this
   file.
7. An independent verifier reported **PASS** or **PASS WITH FINDINGS** on the branch
   head. Findings get fixed on the branch or become tickets with acceptance criteria.
8. Merged to `master` with `--no-ff` (`Merge feat/<x>: M1 <task> <summary>`); branch and
   worktree deleted.
9. The status board (§3) is updated in the same merge.

### 4.4 Verification protocol

Every WP is tested on its branch, before merge, by someone (person or agent) who **did
not write it**. Use an Opus-class model (§4.9) for this.

The verifier:

1. Reads the WP, the cited SPEC/PLAN/VERIFICATION lines and the diff (`git diff master...<branch>`).
2. Runs the full definition of done (§4.3) from a clean build.
3. Tries to break the acceptance criterion **adversarially**: different write orders,
   boundary values, bypassing client filters, killing the process, perturbing a noise
   function to check that the gate catches it.
4. Checks for invariant violations the lint can't see: sim state copied into Bevy and
   then read back, presentation reaching into sim storage, `f32` reaching an input,
   store iteration order used to rebuild state.
5. Reports with this template:

```
## Verification report — <WP id> on <branch> @ <commit>
Verdict: PASS | PASS WITH FINDINGS | FAIL
Ran: <commands, profiles, platforms>
Acceptance: <each criterion → met / not met, with the evidence (test name, measurement)>
Invariants: <any concern, or "none found">
Findings:
  F1 [severity: high|medium|low] <what> — <where (file:line)> — <suggested fix> — <acceptance for the fix>
  F2 ...
Budget numbers: <measured vs SPEC.md §15>
```

FAIL blocks the merge. PASS WITH FINDINGS can merge if every finding is low or medium
and has a ticket. High findings get fixed on the branch first.

### 4.5 CI expectations (`.github/workflows/ci.yml`)

- `test` matrix: ubuntu-24.04 / windows-2025 / macos-15 × debug / release. Each leg runs
  the rustflags guard, preflight, host-triple guard, build, test, fingerprint, lint and
  vocabulary lint, records and traces the M0 gate runs, writes the worldgen and save gate
  files, replays the edit-replay session, and uploads all of them.
- `worldgen-gate`, `save-gate` (per OS), `edit-replay-gate`, `crossplat` (M0 replay): download every
  platform's artifacts and compare. `fmt-clippy` runs separately.
- `nightly.yml`: replay fuzz and a 1,000,000-tick long run (M0 testsim), filing an issue
  on failure.
- Matrix legs never fail fast (we need to see which platforms disagree).
- Branch protection on `master` must require every one of those jobs. That can only be
  set once the repository is pushed (WP M1-CI).

### 4.6 Golden regeneration

From `crates/polytope-worldtool/README.md`. **Only** when output is *meant* to change (new
stack version, reviewed world change, record format bump). **Never** to make a red gate
green.

1. On the reference platform (x86-64 Windows, pinned toolchain, clean tree):
   `cargo run --release --locked -p polytope-worldtool -- gate --out-dir <tmp> --golden-out crates/polytope-worldtool/golden/roots.txt`
   (save gate: `save-gate … --golden-out crates/polytope-worldtool/golden/save.txt`).
2. Run again into another directory; `verify` / `save-verify --expect-platforms 2` must
   pass across the two runs.
3. Rebuild (goldens are compiled in), commit the golden **with** the change that caused
   it, and say why in the commit message. CI cross-checks all three platforms.
4. The verifier checks that the golden diff is explained by the change, and that a
   deliberately perturbed build still fails the gate with a diagnostic naming the first
   divergent section.

The edit-replay golden (`edit_replay.log`, the scripted session, and `edit_replay.txt`)
follows the same procedure; its commands are in the README. Its first version was made on
x86-64 Linux, a deviation from step 1: no Windows build was possible on that machine. CI
compares all three platforms with it.

### 4.7 Picking up a ticket

1. Check the status board and the workstream table (§6). Take the next item in your
   workstream's queue whose dependencies are Done.
2. Put your team in the WP's **Owner** line in a small `docs/…` commit, or tell the
   coordinator, so nobody else takes it.
3. Read the cited sources. If the WP needs something the spec doesn't say, stop and list
   it as an open question (§7) before you build it.
4. Branch, build, test, ask for verification, merge (§4.1–4.4).

### 4.8 Avoiding conflicts between teams

- Each workstream **owns** crates or directories (§6). Changes outside them go through
  the owning team, as a small PR they review or as a request.
- Shared hot files need a heads-up to every team before you edit them: root
  `Cargo.toml` / `Cargo.lock` (dependency bumps), `xtask/src/lint.rs` (`CRATE_CLASSES`,
  `POLICY_OVERRIDES`), `.github/workflows/*.yml`, `crates/polytope-bridge/src/sim.rs`
  (`TickOutput`, `InputCommand` wiring), `crates/polytope-sim-core/src/lib.rs`
  re-exports, and the goldens.
- Record formats (`crates/polytope-store/src/record.rs`) and `INPUT_VERSION` are
  versioned. Bump the version; never change a layout in place.
- Lockfile conflicts: merge `master`, run `cargo update -w --locked` (it should be a
  no-op); if it isn't, the newer branch redoes its `cargo add`.

### 4.9 Model and staffing guidance

The owner's preference for AI-agent teams:

| Work | Model |
|---|---|
| Design-critical work: new milestone kits, canonical encodings, Merkle layouts, determinism audits, cross-platform gate design, verification of every WP | **Claude Opus 5.6** (`claude-opus-5-6`) |
| Implementation of a specified WP, tests, tooling, UI widgets | **Claude Sonnet 5.6** (`claude-sonnet-5-6`) |
| Bulk mechanical edits (renames, doc-reference fixes) | A smaller model is fine, still verified by Opus |

The pattern so far: developer agents on separate branches and worktrees, one independent
Opus-class verifier per branch, findings turned into follow-up tickets. Human teams can
use the same split: one author, one reviewer who didn't write it.

---

## 5. Dependency graph

Arrows mean "must be done before". Boxes with no arrow between them can run in
parallel.

```mermaid
graph LR
  subgraph M1["M1 (current)"]
    E5[E5 budget<br/>in review] --> E4[E4 remesh-on-edit]
    F4[F4 targeting<br/>in review] --> F5[F5 client save/load]
    F4 --> F6[F6 edit-replay gate]
    F5 --> F6
    E4 --> H1[H1 budgets]
    G1[G1 scroll] --> G2[G2 virtual list]
    G3[G3 text input]
    G4[G4 rich text]
    G5[G5 focus/nav]
    G6[G6 theming]
    G2 --> G7[G7 M1 screens]
    G3 --> G7
    G4 --> G7
    G5 --> G7
    G6 --> G7
    F5 --> G7
    HD[Hardening tickets H-*] --> H2[H2 soak]
    F6 --> H2
    F6 --> H3[H3 fuzz]
    F6 --> CI[M1-CI push + CI green]
    CI --> SIGN[M1 sign-off]
    H1 --> SIGN
    H2 --> SIGN
    H3 --> SIGN
    G7 --> SIGN
  end
  SIGN --> M2[M2 physics]
  SIGN --> M3[M3 genome + schema DSL + editors]
  VIV[Vivarium decision] --> M3
  M2 --> M3
  M3 --> M4[M4 authority, crystals, inventory]
  M2 --> M5[M5 spells, prefabs]
  M4 --> M5
  M4 --> M6[M6 combat, multiplayer: fun gate]
  M5 --> M6
  M6 --> M7[M7 sharding, transit, interest mgmt]
  M7 --> M8[M8 verification, VDF, circuits]
  M3 --> M9[M9 ecosystem]
  M7 --> M9
  SIGN --> M10[M10 GI renderer]
  M7 --> M11[M11 sieges, cities, dungeons]
  M8 --> M11
  M9 --> M12[M12 content, launch]
  M10 --> M12
  M11 --> M12
```

M1-CI is shown after F6 because F6 adds the last gate, but **the first push should not
wait for F6**: push as soon as E5 and F4 are verified, so CI can start finding
first-run problems (`M0-COMPLETION.md` §5: "expect first-run YAML friction").

Notes on the later-milestone edges (spec §18 orders the milestones; the finer edges are
**proposal**, derived from what each milestone consumes):

- M2 needs M1's density field (invariant 12). M3's creatures need M2 bodies for
  collision, and the M1 mesher (SPEC.md §9.3).
- The M3 schema DSL is the input to M4's material schema, M5's spell IR and M8's circuit
  pipeline. Spec §20.4 calls circuit-compilability "the single most important thing for
  the M3 schema workstream". **Staff it at M3 open with the most senior design capacity.**
- M10 depends only on M1's separate light-dirty path (SPEC.md §9.5, PROJECT §3.7). A
  renderer team can prototype it on a branch in parallel from M2 on.
- Long-lead spikes that run alongside: combat feel (R23, now), VDF step-rate on the
  hardware floor (R22, before M8), Rapier determinism audit sizing (R15, at M1
  sign-off).

---

## 6. Parallel team plan

Ticket IDs are defined in `roadmap/m1-remaining.md`.

| Workstream | Owns (crates / paths) | Ordered queue | Suggested size and model |
|---|---|---|---|
| **W1 World/Store** | `polytope-voxel`, `polytope-worldgen`, `polytope-store`, `polytope-worldtool` (gate files shared with W7), `sim-core/src/terrain*`, `sim-core/src/edit*` | H-D5-HANG → H-D5-SLOT → H-D5-IMPORT → H-D4-HEAD → H-D5-UNTESTED → H-D5-THIN → H-TMP → T-SECTIONS → H-C8 → H3 fuzz targets (with W7) → M2 chunk-entity voxel groups | 2 people; Sonnet 5.6 implements, Opus 5.6 verifies anything touching encoding or hashing |
| **W2 Client/Render** | `polytope-mesh`, `polytope-client` (except UI), `polytope-bridge/src/present/` | Land E5 → E4 → H-F4-VIS → H-F2 → H-LOD → H1 frame/memory budgets → M10 prep (light path) | 2 people; Sonnet 5.6 |
| **W3 Sim/Bridge** | `polytope-sim-core` (except terrain/edit), `polytope-bridge` (except `present/`) | Land F4 → H-SINK (with W2) → F5 → F6 (with W7) → H-SCAFFOLD → M2 handoff notes | 1–2 people; Opus 5.6 for F6 design, Sonnet 5.6 implements |
| **W4 UI** | `polytope-ui`, new `polytope-client/src/ui/` | G1, G3, G4, G6 in parallel → G5 → G2 → G7 | 2–3 people; Sonnet 5.6. Budget months (spec §17, R24). |
| **W5 Physics (M2 prep)** | new `polytope-physics` (branch only until M1 signs off) | Rapier audit sizing spike → M2 kit draft → M2 packages | 2 people; Opus 5.6 for the audit and the kit |
| **W6 Creatures/Vivarium** | Vivarium repo; later `polytope-genome`, `polytope-morphogen`, `polytope-anim` | Vivarium 7.3/7.4 verification → 7.5 → Phase 5 decision → M3 kit draft → M3 packages | 2 people; Opus 5.6 verifies |
| **W7 Tooling/CI** | `xtask`, `.github/workflows/`, `polytope-benches`, the golden procedure | M1-CI → F6 CI jobs (with W3) → H2 nightly soak → H3 nightly fuzz → M0 deferral D2 (bench regression gate) → H-SAVEGATE-YAML | 1 person; Opus 5.6 for gate logic |
| **W8 Net (later)** | `polytope-netsim`; later `polytope-net`, `polytope-server` | M0 deferral D1 closes with the first CI run → M6/M7 kit drafts | Starts at M6 |
| **W9 Design/Schema (later)** | later `polytope-schema` | M3 schema DSL (spec §20) | Opus 5.6 plus the most senior designer, from M3 open |

A workstream may read anything but only writes its own paths (§4.8). M2+ workstreams
(W5, W6 engine side, W8, W9) work on branches or in separate repos until M1 signs off.

---

## 7. Open questions needing an owner decision

Choices the code made where SPEC.md was silent. Each is documented in place. They need
explicit sign-off from the engine lead, because changing any of them later moves golden
roots or breaks saved worlds.

| # | Decision taken | Where | Why it matters |
|---|---|---|---|
| Q1 | Initial world = **4×4 torus** of chunks, horizontal period 4096 m; chunk `k` at grid `(k % 4, k / 4)` | `crates/polytope-worldgen/src/layout.rs` | Fixes the noise period and the golden roots. Spec §3 leaves the extent to the adjacency graph. |
| Q2 | **−512 m datum**: `gen_origin` y = −512; voxel `y ∈ [−512, 512)` | `layout.rs`, `crates/polytope-sim-core/src/edit.rs` (`Y_MIN`) | Every coordinate and section index depends on it |
| Q3 | `MAX_FILL_VOLUME = 4096` (16³), chosen so the box fits the 25 m reach ball | `edit.rs:70` | Bounds worst-case tick cost; part of the input contract |
| Q4 | `Mine` on air rejected; `Place` needs an empty target (material 0) and makes density 255; `Place` with material 0 invalid | `edit.rs` ~492–520 | Rejections are replayed, and become authority rules at M7 |
| Q5 | A non-empty material at density 0 is accepted | `crates/polytope-voxel/src/voxel.rs:46` | Canonical form and collision semantics |
| Q6 | A deposit is exhausted when every member voxel is mined | `crates/polytope-worldgen/src/density/deposit.rs:58` | M4 yields attach here |
| Q7 | Bit-packing layout, voxel-branch tree layout, tree-hash layout, store key layout, descriptor widths (`gen_seed u64`, `StackId u32`) | `voxel/src/section.rs:584`, `voxel/src/branch.rs:54`, `sim-core/src/hash.rs:60`, `store/src/store.rs:29`, `worldgen/src/descriptor.rs:74,78` | All are hash- or persistence-relevant formats |
| Q8 | M1 edits address **one chunk** (`VoxelCoord` is chunk-local) | `edit.rs` module docs | Multi-chunk play and M7 need world-level addressing. **Answered 2027-01-01 (M2 D-1): chunk id + chunk-local coordinate, input log v2; a box across a border is rejected.** Until M2 C1 lands, F6 keeps with chunk-local coordinates: a log names its seed, chunk and descriptor and carries a log and an input version, so a later answer is a version bump and a regenerated edit-replay golden (`crates/polytope-worldtool/src/replay.rs`). |
| Q9 | F4 raycasts against the **voxel field** via `bridge::VoxelView`, not "against the render mesh" as PLAN.md F4 says | `feat/f4-targeting` | Arguably better (no LOD mismatch) and still presentation. PLAN.md F4 should be amended to match. |
| Q10 | The sim measures reach from the actor's voxel (`edit.rs`, "Reach"); F4 reports "reach from eye 1.6 m" | `edit.rs`, `feat/f4-targeting` | The verifier must confirm the sim, not only the client, defines the reach origin, and that both agree |
| Q11 | Fluids: PROJECT §3.11 (owner direction 2026-12-05) asks for a water material and a queryable water presence. Spec v1.0 has no fluid model. | `.claude/PROJECT.md` §3.11 | **Answered 2027-01-01 (M2 D-2):** static water in M2; **flowing water is required before launch** (FLUID-FLOW, later-milestones M9). A liquid's density byte is its fill level |
| Q12 | Initial `params` = `ReferenceParams::reference_v3`; blend-profile field reserved | `worldgen/src/descriptor.rs`, `density/mod.rs` | Version bumps move goldens |
| Q13 | Spec §17 says "Bevy UI only. No external dependency", but `README.md` "Bevy pin" step 6 talks about bumping `bevy_egui` "from phase G" | `README.md` | Pick one. Per the spec, the README step should go. |
| Q14 | A load refuses to replay more than **30 days** of empty ticks towards a tick read from disk (`MAX_EMPTY_GAP`) | `crates/polytope-worldtool/src/persister.rs`, `crates/polytope-bridge/src/save.rs` | **Decided by F5:** the client checkpoints every 5 minutes, idle or not, and on save, quit and world creation, so the gap never gets near 30 days |
| Q15 | The head record is stored twice, in the same commit; store **layout version 3** | `crates/polytope-store/src/store.rs` | **Decided 2026-12-27: breaking old saves is fine, M1 has not shipped.** Existing redb files (layouts 1 and 2) are refused with an error that says so. The canonical export and its golden are unchanged |
| Q16 | `polytope-ui` uses the text editing of `bevy_text`; the keys reach it through `bevy_ui_widgets`, which Bevy marks **experimental** but its default features include | `crates/polytope-ui/src/text_input.rs` | Spec §17 says "no experimental crate". Nothing of ours names it. The alternative is about 350 lines of input glue of our own |
| Q17 | The client commits the input log **once a second**, not once a tick, so a killed process loses at most the last second; after a failed save it retries every 30 s with a whole checkpoint | `crates/polytope-bridge/src/save.rs` | SPEC §10 sets no interval. A commit waits for the disk, on the sim thread. **Accepted by the owner 2027-01-01** |
| Q18 | A save is a directory holding `world.redb`; `--save` without `--seed` or `--chunk` takes the save's, and with a different one is refused. A world is one chunk (Q8), so a save is too | `crates/polytope-client/src/save.rs`, `crates/polytope-bridge/src/save.rs` | SPEC §10 names no file layout. **Accepted by the owner 2027-01-01**; "a save is one chunk" is superseded in M2 (D-1) |
| Q19 | A load never writes to the file it loaded: the world goes into a new file that replaces the save, and the old one, copied byte for byte before redb opens it (redb repairs a killed save in place), is kept as `world.redb.bak` (one generation, replaced at every load) | `crates/polytope-bridge/src/save.rs` | A damaged file can load and then abort the process at its first write. Costs one rewrite per load (about 0.2 s for a 7 MB save) and needs room for two more copies. **Accepted by the owner 2027-01-01** |

Inconsistencies between documents, for a docs pass (owner: engine lead):

- `.claude/PROJECT.md` marks M0 "Complete"; `M0-COMPLETION.md` says engineering is
  complete but not signed off.
- `.claude/CLAUDE.md` lists commands that don't exist yet (§4.2).
- Spec §3 says a chunk "divides into 32 meshing chunks of 32 voxels"; M1 calls these
  sections (SPEC.md §4 already overrides it). Spec §16's crate list (`polytope-render`,
  `polytope-tools`, PRNG inside `polytope-fixed`) differs from the repo (`polytope-mesh`,
  `polytope-worldtool`, separate `polytope-rng`/`-field`/`-f64`). Spec §4's "LOD octree
  above base" is presentation-only downsampling in M1.

---

## 8. Risks

From spec §19, with the current position on each. Severity is the spec's.

| ID | Risk | Sev. | Current position | Owner workstream |
|---|---|---|---|---|
| R7 | Nondeterminism found late | Critical | Lint, M0 gates, worldgen and save gates exist and run on GitHub, but the cross-platform comparison **has never happened**: macOS release fails a timing test first (§3.2). A one-off check found macOS, Linux and Windows equal on both goldens. Until the gates run on every merge, still the biggest near-term risk. | W7 (M1-CI) |
| R8 | Genome→animation quality below acceptable | Critical | Vivarium Phase 7 in progress; no decision yet | W6 |
| R23 | Combat feel fails at M6 | Critical | No prototype yet. Spec §22 says start now. **Proposal:** a throwaway combat-feel prototype outside the repo. | Title team |
| R15 | Rapier determinism audit overruns | High | Not sized. **Proposal:** a two-week sizing spike at M1 sign-off. | W5 |
| R3 | Renderer hardware target | High | Flat shading; LOD cost measured but only partly recovered | W2 |
| R24 | Bevy UI widget layer underestimated | Medium | G1–G6 in review; the M1 screens (G7) wait for F5 | W4 |
| R22 | VDF step-rate hardware variance | High | Spike before M8 | W8 |
| R9, R16, R19, R20 | Info cheats, Sybil/eclipse, auto-ban abuse, input-timing cheats | High | M7/M8 concerns | W8 |
| R14, R13 | Per-instance crystal memory, crystal arbitrage | High / Med | Deposits are per-deposit and computed (C6 got this right) | W1 → M4 |
| R17 | Player prefabs degrade perf | Medium | M5 bake budgets | M5 |
| R25 | Combat substrate extraction between titles | Medium | Keep title-one combat in its own crate (spec §21) | M6 |
| **Local (proposal)** | Persistence single points of failure (D4 head record, D5 hang) | Medium | Tickets H-D4-HEAD, H-D5-HANG, in review | W1 |
| **Local (proposal)** | LOD read cost; streaming memory without unloading | Medium | Tickets H-LOD, H-F2 | W2 |
| **Local (proposal)** | 92 unpushed commits on one machine | High | Push (M1-CI) as soon as the in-review branches are verified | W7 |
