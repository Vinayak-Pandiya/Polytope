# Polytope M1 — Verification & Exit

Test plan, then the sign-off checklist that gates M2.

---

## 1. Test plan

### 1.1 Canonical form — the highest-risk area

| Test | Asserts |
|---|---|
| Write-order independence | Random content written in N random orders → one canonical encoding, one hash |
| Overwrite-and-restore | Write, overwrite, restore original → hash equals the original |
| Palette growth and shrink | Grow a palette past a bit-width boundary, then remove entries → canonical encoding equals a fresh write of the final content |
| Uniform collapse | Any section whose voxels are all equal encodes as uniform, never as a one-entry palette |
| Unused entries | No canonical encoding contains an unused palette entry |
| Dense fallback | A section forced past 4,096 distinct values round-trips and hashes canonically |

Property tests with a **fixed committed seed**, per M0 practice.

### 1.2 Voxel hashing and the tree

| Test | Asserts |
|---|---|
| Path-only rehash | A single-voxel edit recomputes exactly the path to the root (counted) |
| Section inclusion | Inclusion path for one section verifies against chunk and world roots |
| Deposit inclusion | Same for one deposit counter |
| Generated default | Unedited chunk root via on-demand defaults equals the root from explicitly generating and hashing every section |
| M0 regression | Entity branch and M0 testsim gates unchanged |

### 1.3 Worldgen determinism

| Test | Asserts |
|---|---|
| Noise grid | OpenSimplex2 2D/3D bit-identical across platforms over a fixed grid |
| Periodicity | `sample(x) == sample(x + period)` bit for bit; no mesh discontinuity at the wrap seam |
| Fractal stacks | Bit-identical across platforms; octave counts fixed |
| Descriptor purity | Moving a chunk in the adjacency graph leaves its generated roots unchanged |
| Quantization ties | Constructed inputs landing exactly on a quantization boundary resolve identically everywhere |
| Operation audit | Worldgen crate passes the M0 `f64` permitted-operation audit |
| Worldgen gate | Fixed chunk set, fixed seed → golden roots on all three platforms |

### 1.4 Edits

| Test | Asserts |
|---|---|
| Replay | Recorded edit sequences replay to identical per-tick roots |
| Reach rejection | An edit beyond 25 m, submitted with the client filter bypassed, is rejected by the sim |
| Rejection replay | Rejected edits are rejected identically on replay |
| `FillBox` bounds | Above the declared maximum volume rejects |
| Materialize-on-edit | First edit to an unedited section produces the same root as editing an explicitly pre-generated copy |
| No `f32` in input | Static check: `InputCommand` and everything it contains is integer-only |

### 1.5 Deposits

| Test | Asserts |
|---|---|
| Deterministic identity | `DepositId`s identical across platforms and across regeneration |
| No per-voxel storage | Memory and type inspection confirm no per-voxel deposit field |
| Exhaustion | Counter stops at zero; further mining does not underflow |
| Laziness | Counters exist only for deposits that have been mined |

### 1.6 Persistence

| Test | Asserts |
|---|---|
| Round trip | Save → load → identical root |
| Cross-platform load | Save on each platform, load on the other two → identical roots |
| Compaction | Snapshot + compaction + load → identical root; no record discarded before its snapshot verifies |
| Crash safety | Randomized kills during save and compaction → every load matches pre- or post-save state, never a third state |
| Versioning | Unknown record versions fail cleanly |
| Save size | An explored-but-unedited world's save contains no section data |

### 1.7 Meshing

Presentation domain — correctness is visual, not bit-exact.

| Test | Asserts |
|---|---|
| Resolution agnosticism | Same mesher handles a section, a 0.1 m synthetic field, and a 4 m synthetic field |
| Seams, equal LOD | No cracks between adjacent sections across a test region |
| Seams, LOD transitions | No holes visible from a scripted camera sweep over the test terrain |
| Remesh latency | Edit visible on the first presented frame after its applying tick, measured |
| Schedule split | Mesh-dirty and light-dirty paths exist independently |
| Collision independence | Static check: no sim crate depends on `polytope-mesh` |

### 1.8 Client and bridge

| Test | Asserts |
|---|---|
| Sim independence | Sim ticks at 30 Hz while render is artificially stalled |
| One-way boundary | Presentation holds no mutable reference into sim storage |
| Interpolation | Smooth entity motion at 30, 60, 144 Hz display rates |
| Scaffold | Walks, climbs steps, never passes through solid voxels; position replays identically |
| Edit-replay gate | Recorded client session → bit-identical per-tick world roots on all three platforms |

### 1.9 UI

| Test | Asserts |
|---|---|
| Virtualization | 10,000-item list at ≥ 60 fps; instantiated entity count bounded by visible rows |
| Text input | Cursor, selection, clipboard, and a non-Latin IME on at least one platform |
| Navigation | Every M1 screen operable by keyboard alone and by gamepad alone |
| Theming | Token swap restyles all widgets; no colour literals in `polytope-ui` |

### 1.10 Soak and fuzz

Nightly long-run (≥ 25 chunks, 100,000 edits, save/load/replay, root comparison) and
nightly fuzz of edit sequences and canonical-form transitions.

---

## 2. Exit criteria

M1 is complete when **every** line is true.

### Determinism

- [ ] **Worldgen gate** green and blocking, green for ≥ 10 consecutive merges.
- [ ] **Edit-replay gate** green and blocking, green for ≥ 10 consecutive merges.
- [ ] **Save/load gate** — save on any platform, load on any other, identical roots.
- [ ] Each gate has been observed rejecting a deliberately broken build, with a
      diagnostic naming the first divergent tick and section.
- [ ] **M0 gates still green** — fixed-point and strict-`f64` testsim, unchanged.
- [ ] Canonical-form property tests pass, including every §1.1 case.
- [ ] Section and deposit inclusion paths verify against the world root.

### Architecture

- [ ] No sim state in Bevy's ECS; `polytope-bridge` is the sole sim↔presentation
      crossing, enforced by lint.
- [ ] No sim crate depends on `polytope-mesh`, Bevy, serde, or a third-party noise crate.
- [ ] Worldgen is callable only as `f(descriptor, section_index)`.
- [ ] Mesher is resolution-agnostic, demonstrated on three resolutions.
- [ ] No `f32` anywhere in `InputCommand`.
- [ ] Reach is enforced by the sim, demonstrated with the client filter bypassed.
- [ ] Kinematic scaffold under ~400 lines and clearly marked for M2 replacement.

### Function

- [ ] Walkable, editable, savable single-player world with hills, caves, overhangs, and
      strata, 1 km view distance, no visible seams.
- [ ] Deposits generate, deplete, and persist, with no per-voxel storage.
- [ ] UI widget layer passes §1.9; the three M1 screens are built entirely from it.
- [ ] Crash-safe persistence per §1.6.

### Operational

- [ ] Every `SPEC.md` §15 budget met, or a written analysis per miss.
- [ ] Nightly soak and fuzz green for **two weeks**.
- [ ] Bevy version pinned and upgrade procedure documented.
- [ ] Named deferrals recorded with owners and due milestones.

### Explicitly not required

Physics, creatures, crystals, inventory, authority, prefabs, combat, networking,
multiplayer, global illumination, biome content, node-graph editors. If any exist in the
repo at exit, review them for removal.

---

## 3. Sign-off

| Role | Confirms |
|---|---|
| **Engine lead** | Exit criteria met; the voxel branch genuinely extends the M0 tree; no known determinism gaps |
| **Infrastructure / CI owner** | All five gates block, retain artifacts, and alert |
| **A developer who did not write M1** | Built from a clean checkout on their own machine, generated a world, edited it, saved on one platform, and loaded it on another with matching roots — following only the README |
| **Presentation lead** | Meshing, LOD, UI, and client quality acceptable as a base for M2–M5 |

## 4. If M1 slips

**Worldgen diverges across platforms.** Almost certainly a noise path using an operation
outside the M0-proven `f64` set, or a quantization tie. This is exactly what the gate is
for. Do not add a tolerance; do not fall back to a third-party crate that "seems
deterministic." Find the operation.

**Canonical form keeps breaking.** Likely too many representation transitions with
subtly different canonicalization paths. Consolidate to one canonicalization function
called from every write path, and make the property test harsher, not softer.

**Meshing or LOD quality disappoints.** Presentation-only, so it cannot block
determinism — but it can block the sign-off. Prefer shipping skirts and deferring to M10
over sinking weeks into stitching now.

**The UI widget layer runs long.** Expected; the spec says months. Descope *screens*, not
*widgets*: M3's editors need the virtualized list, text input, and focus navigation, and
those are the ones not to cut.
