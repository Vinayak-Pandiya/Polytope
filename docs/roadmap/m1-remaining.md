# M1 — Remaining Work Packages and Hardening Tickets

Part of the [collaborator roadmap](../ROADMAP.md). Sources: `.claude/SPEC.md`,
`.claude/PLAN.md`, `.claude/VERIFICATION.md`, the
[engine spec](../../.claude/polytope-spec-v1.0.md), and the code on `master` = `4fc73e3`.

Every package follows the workflow and definition of done in ROADMAP §4. "Class" is the
crate class from ROADMAP §2.3. Team sizes and models follow ROADMAP §4.9.

**Parallel lanes in M1 right now:**

- Lane 1 (W2): E5 → E4 → H-F4-VIS / H-F2 / H-LOD → H1
- Lane 2 (W3): F4 → F5 → F6
- Lane 3 (W4): G1, G3, G4, G6 at once → G5 → G2 → G7
- Lane 4 (W1): the H-D*/H-C8 persistence and worldgen tickets, then T-SECTIONS
- Lane 5 (W7): M1-CI now, then F6 CI jobs, H2, H3

Lanes don't share files except the hot files listed in ROADMAP §4.8.

---

## Package template

Each WP gives: **ID · Goal · Spec refs · Depends on · Owns (files, class) · Steps ·
Pitfalls · Tests · Acceptance · Budget · Team/model · Parallel with**.

---

## WP E5 — Land the meshing budget branch

| | |
|---|---|
| Goal | Verify and merge `feat/e5-mesh-budget` (`48d6437` flap snapping + cheaper LOD field/nets; `38659bd` release-only budget tripwire) |
| Spec refs | PLAN.md E5; SPEC.md §15 ("Mesh one section, LOD 0 < 1 ms, single core"); VERIFICATION.md §1.7 |
| Depends on | — |
| Owns | `crates/polytope-mesh/src/{lod.rs,nets.rs}`, `crates/polytope-bridge/src/present/`, `crates/polytope-benches` (presentation / boundary-present / tooling) |
| Team/model | Verifier: Opus 5.6. Fixes: the original developer, Sonnet 5.6 |
| Parallel with | Everything except E4 |

**Steps for the verifier**

1. Run the release timing test and record median/p90 for LOD 0 and the remesh-corner
   case. Branch numbers: LOD0 median 0.55 ms, remesh corner 4.2 ms.
2. Confirm the tripwire is **release only** and asserts a regression threshold, not the
   budget itself (same pattern as `50f594b`: "timing asserts are a regression tripwire,
   not the budget").
3. Re-run E3's seam tests and the ray-hole regression (`d08a91f`) with the new flap
   snapping. The branch reports **one visible hole on the course**. Find it (camera
   position, LOD pair) and either fix it here or file it as H-E3-HOLE with a camera
   path that reproduces it.
4. Write down the LOD cost finding: only 10–25% of the LOD build cost was recovered.
   That goes into ticket H-LOD; it doesn't block E5, because E5's criterion is LOD 0.

**Acceptance**: PLAN.md E5 — "< 1 ms per section at LOD 0 single-core on the reference
machine, or a written analysis". The analysis (if the remesh corner counts) goes in
`BENCHMARKS.md` under an M1 heading.

---

## WP F4 — Land targeting and edits

| | |
|---|---|
| Goal | Verify and merge `feat/f4-targeting` (`ad864ac` F3 follow-ups: WouldBury rejection, nearest-free recovery, bounds-first solid, saturating position, Newton-sqrt intent normalisation, F1 flaky tests fixed by polling; `638c1a2` F4: raycast via `bridge::VoxelView`, Mine/Place, keys 1–9, reach from eye 1.6 m, HUD rejections) |
| Spec refs | PLAN.md F4; SPEC.md §8.2; VERIFICATION.md §1.4 ("Reach rejection", "No `f32` in input"); spec §3 (25 m interaction cap) |
| Depends on | — |
| Owns | `crates/polytope-sim-core/src/player/` (sim, strict f64), `crates/polytope-client/src/input.rs`, `crates/polytope-bridge/src/` |
| Team/model | Verifier: Opus 5.6 |

**Steps for the verifier**

1. **Bypass test**: submit a `Mine`/`Place` at 26 m directly through the bridge (no
   client filter) and assert the sim rejects it with `OutOfReach`, and that the rejection
   replays identically. PLAN.md F4: "Test the rejection by bypassing the client filter
   deliberately."
2. Static check that `InputCommand` and everything inside it are integer-only
   (VERIFICATION.md §1.4).
3. **Reach origin (ROADMAP Q10)**: the sim measures reach from the actor's voxel
   (`edit.rs`, "Reach"); F4 reports "reach from eye 1.6 m". Confirm which one the sim
   enforces and that the client filter is never stricter than the sim in a way that
   hides sim bugs. If the sim origin changed, `INPUT_VERSION` or the rejection semantics
   may have changed, so check that the save golden didn't move unexplained.
4. Raycasting against the voxel field rather than "the render mesh" (PLAN.md wording)
   is allowed: it is presentation, `f32`, and becomes an integer coordinate. Record the
   deviation as Q9.
5. Scaffold line count: `player/mod.rs` was 309 lines and the branch adds ~146 lines
   there. Confirm it is still "under ~400 lines" (PLAN.md F3) or file H-SCAFFOLD.
6. Visibility of placed blocks and mined pits is poor. File it as **H-F4-VIS** (below)
   unless the fix is trivial.

---

## WP E4 — Remesh-on-edit, with separate mesh-dirty and light-dirty paths

| | |
|---|---|
| Goal | An edit is visible on the first presented frame after its applying tick, measured; a light-dirty path exists and is exercised even though it does nothing yet |
| Spec refs | PLAN.md E4; SPEC.md §9.5; spec §5 ("Mesh rebuild is synchronous on voxel change … Lighting recalculation queues separately"); PROJECT §3.7 |
| Depends on | E5 merged (same files) |
| Owns | `crates/polytope-client/src/world.rs`, `crates/polytope-bridge/src/sim.rs` (`TickOutput`; coordinate with W3), `crates/polytope-mesh` (presentation, boundary) |
| Team/model | 1 person, Sonnet 5.6; Opus 5.6 verifies |
| Parallel with | F5, G*, W1 tickets |

**Steps**

1. Today the client meshes at most `REMESH_BUDGET = 16` dirty sections per frame,
   nearest to the camera first (`world.rs`), and mixes streaming arrivals with edit
   dirties in one `BTreeSet`. That can push an edit's remesh past the next frame.
   Split the queue in two: **edit-dirty** (from `TickOutput.remesh` for ticks with
   accepted edits) and **stream-dirty** (arrivals). Edit-dirty sections are meshed in the
   same frame, before the budget applies to streaming. One edit can dirty up to 7
   sections (itself plus face/edge/corner neighbours; `TickOutput.remesh` already
   includes border-reading neighbours), and a `FillBox` of 16³ can touch at most 8
   sections plus neighbours.
2. Add a `light_dirty: Vec<SectionIndex>` (or a separate channel) to `TickOutput`,
   produced independently of `remesh`, and a client system `relight` that consumes it
   and does nothing yet except count. Don't derive one from the other inside the
   client; PROJECT §3.7 says they must be independent paths.
3. Measurement: stamp the applying tick on the edit-dirty entry, and when the mesh for
   that section is swapped in, record `frames_after_tick`. Add a client test mode (or
   bench) that performs N scripted edits and asserts `frames_after_tick == 1` for all.
4. If meshing 7 sections in one frame breaks the frame budget, mesh them in parallel
   (rayon is fine in presentation) rather than deferring.

**Pitfalls**: don't let the client decide which sections an edit affects (presentation
stays dumb; the bridge already hands over `remesh`). Don't merge the light path into the
mesh path "for now".

**Tests**: unit test of the split queue ordering; an integration test using a stalled
render and a burst of edits; a test that light dirt is taken with no mesh dirt
(`light_dirt_needs_no_mesh_dirt`). There is no test for `light_dirty` emitted with an
empty `remesh`: by construction every accepted edit dirties its own section's mesh.

**Acceptance**: PLAN.md E4 verbatim; VERIFICATION.md §1.7 "Remesh latency", "Schedule
split".

**Budget**: SPEC.md §15 "Edit → visible remesh: first presentation frame after the
applying tick".

---

## WP F5 — Save/load in the client

| | |
|---|---|
| Goal | New world from seed, save, quit, load, continue |
| Spec refs | PLAN.md F5; SPEC.md §10; VERIFICATION.md §1.6 |
| Depends on | F4 merged (same bridge files); D3–D5 (done) |
| Owns | `crates/polytope-bridge/src/{sim.rs,source.rs,world.rs}` (boundary), `crates/polytope-client/src/main.rs` (presentation) |
| Team/model | 1 person, Sonnet 5.6; Opus 5.6 verifies |
| Parallel with | E4, G1–G6 |

**Steps**

1. Add `--save <dir>` to the client (as `.claude/CLAUDE.md` already documents:
   `-- --seed 42 --save saves/dev`). If the directory has a store, load it; otherwise
   create a world from `--seed`.
2. The sim thread owns persistence. The bridge already depends on
   `polytope-worldtool`; host a `Persister` (`crates/polytope-worldtool/src/persister.rs`)
   on the sim thread over a `RedbStore`. Every applied `TickInput` is appended to the
   delta log; `checkpoint()` runs on a tick-count or size policy and on quit. Presentation
   only sends `SaveNow` / `Quit` control messages; it never touches the store.
3. On load, `load_world` rebuilds `World` from snapshot + log, then the bridge resumes
   ticking from `world.tick()`. The clock restarts from the loaded tick; Bevy `Time`
   is never involved.
4. Store the seed and descriptors with the save (the D4 follow-up added a seed check,
   `17b0b3e`). Refuse to load a save with a different seed or descriptor; don't
   silently regenerate.
5. Quit path: stop accepting input, flush, checkpoint, join the sim thread. Then the
   window closes.
6. Add the G7 save/load menu hook points (commands only; the widgets come from G7).

**Pitfalls**: player position is sim state and must be in the snapshot (it is an entity
in the M0 entity branch; confirm the snapshot v2 entity section covers it). Never save
generated sections (VERIFICATION.md §1.6 "Save size"). Don't iterate redb to rebuild
state.

**Tests**: an integration test with no window: create, apply scripted edits, save, drop
the bridge, reopen, assert `world_root` equal; then apply more edits and compare against
an uninterrupted run of the same inputs (PLAN.md F5: "edits made after load replay
correctly"). A crash test that kills the sim thread mid-checkpoint and reuses the D4
harness (`persister/crash_tests.rs`).

**Acceptance**: PLAN.md F5 verbatim: "root after load equals root at save; edits made
after load replay correctly".

---

## WP F6 — Edit-replay gate

| | |
|---|---|
| Goal | CI replays a recorded client session (walking, flying, mining, placing, a `FillBox`) on all three platforms; per-tick world roots bit-identical; gate blocking |
| Spec refs | PLAN.md F6; VERIFICATION.md §1.4, §1.8, §2 (Determinism exit lines); `.claude/CLAUDE.md` "The gates" |
| Depends on | F4, F5 (recording uses the same input path). Decide Q8 (multi-chunk addressing) first, because the session's input bytes freeze the golden. |
| Owns | `crates/polytope-worldtool/src/` (new `replay` module and subcommand; sim), `xtask/src/crossplat.rs` (tooling), `.github/workflows/ci.yml` (shared with W7), new golden `crates/polytope-worldtool/golden/edit_replay.txt` |
| Team/model | Opus 5.6 designs the file format and diagnostics; Sonnet 5.6 implements; W7 wires CI |
| Parallel with | G*, H-* |

**Steps**

1. **Recording**: `TickOutput.inputs` already carries the exact applied `TickInput`
   bytes per tick. Add a client flag `--record <file>` that writes a versioned,
   hand-encoded log: magic, version, seed, descriptor(s), then `(tick, len, bytes)`
   records. Not serde (invariant 16).
2. Record a reference session of about 2–5 minutes covering every verb PLAN.md F6
   lists, at least one rejected edit of each `RejectReason` the client can produce, and
   at least one bypassed out-of-reach edit injected by a test harness. Commit it under
   `crates/polytope-worldtool/golden/` (keep it small; inputs, not state).
3. `worldtool replay --log <file> --out <trace>` replays headless and writes per-tick
   `(tick, world_root, rejection-stream hash)`. Rejections are tick output, not state,
   and `edit.rs` says replay compares them too.
4. `worldtool replay --verify --dir <artifacts> --expect-platforms 3 [--golden]`
   compares traces and on divergence names the **first divergent tick**, the differing
   chunk and **section** (walk the voxel branch to find the differing leaf) and the
   platforms grouped by root. Reuse the diagnostics style of `xtask crossplat-verify`
   and the C8 gate.
5. CI: each `test` release leg runs `replay` and uploads `edit-replay-<triple>`; a new
   `edit-replay-gate` job compares them and checks the golden. Add it to branch
   protection.
6. Golden: regenerate only by the ROADMAP §4.6 procedure.
7. **Observed rejecting a broken build** (VERIFICATION.md §2): on a throwaway branch,
   perturb one thing (e.g. scan order of `FillBox`, or the step-up height by one ulp)
   and record the CI failure and its diagnostic in the PR.

**Pitfalls**: the client's wall clock decides *when* inputs happen, never *what* the sim
does with them. The log is of applied ticks, so replay is clock-free. Player kinematics
are strict f64 and part of the root, so this gate also gates the scaffold. Don't record
camera rays.

**Acceptance**: PLAN.md F6 verbatim; VERIFICATION.md §2: "green and blocking, green for
≥ 10 consecutive merges", and "observed rejecting a deliberately broken build, with a
diagnostic naming the first divergent tick and section".

---

## WP G1–G7 — UI widget layer

Spec §17: "Bevy UI only. No external dependency, no MPL exposure, no experimental
crate", and "The widget layer is months of engine work, not weeks". SPEC.md §13 gives the
widget list. Crate: `polytope-ui` (presentation, currently a stub). Widgets must not know
about sim rules. Data comes in through plain Rust values the client gets from the
bridge.

**Shared design rules for every G package (proposal, derived from SPEC.md §13 "widgets
compose, and layout is data")**

- Each widget is a Bevy plugin plus a bundle/builder function. Its state lives in its
  own components, and it talks through events (`ScrollChanged`, `TextCommitted`,
  `ItemActivated`, `FocusMoved`).
- No colour, font size or spacing literals in `polytope-ui`; everything reads a
  `Theme` resource of tokens (G6). Write G6's token type **first** so the others build
  on it.
- Each widget gets an example binary under `crates/polytope-ui/examples/` and a headless
  test that drives it through Bevy's `App::update()` with synthetic input.
- Don't add `bevy_egui` (ROADMAP Q13).

| ID | Widget | Steps | Acceptance (PLAN.md) | Depends on |
|---|---|---|---|---|
| G1 | Scroll container | `Overflow::clip` node plus content offset; wheel (line and pixel deltas), drag, scrollbar thumb; nested containers pass leftover scroll to the parent; optional momentum | Nested scrolling, clipping, wheel and drag | G6 tokens |
| G2 | Virtualized list and grid | Fixed item extent (variable extent can come later); keep a pool of `visible + 2×overscan` row entities and rebind data on scroll; items supplied by a `trait ItemSource { len(), bind(index, entity) }`; grid = list of rows | 10,000 items at ≥ 60 fps on the medium tier; instantiated entity count bounded by visible rows, **checked by entity count in a test** | G1 |
| G3 | Text input | Single and multi-line; caret, selection (shift-arrows, mouse drag, double-click word), clipboard (Bevy or OS clipboard via a small platform shim in the client, not a crate in `polytope-ui` if it pulls MPL), IME via Bevy's `Ime` events and `Window::ime_enabled`/`ime_position` | Works with a non-Latin IME on at least one platform (record which; for example Windows + Microsoft Japanese IME) | G6 |
| G4 | Rich text | Spans with style tokens; inline icons as image spans; wrapping that keeps icons with their words | Styled paragraph with inline icons, wrapping correctly | G6 |
| G5 | Focus and navigation | Focus graph from layout order plus explicit overrides; Tab/Shift-Tab, arrows, gamepad D-pad and A/B; visible focus ring from tokens; focus scopes for modal panels | Every M1 screen operable without a mouse (keyboard alone, gamepad alone) | G1–G4 for the widgets it navigates |
| G6 | Theming | `Theme` resource: colour, typography, spacing, radius, focus-ring tokens; a title supplies its own set; a hot swap restyles every live widget | Swapping the token set restyles every widget; **a grep finds no colour literals in `polytope-ui`**. Add that grep to CI (W7). | — |
| G7 | M1 screens | Debug overlay (tick, root prefix, FPS, sections loaded, rejections); material picker on the G2 grid feeding the F4 keys 1–9 selection; save/load menu with G3 text input for save names (uses F5's commands) | Built entirely from G1–G6 widgets | G1–G6, F5 |

**Team**: 2–3 people (Sonnet 5.6). G1, G3, G4 and G6 can start the same day once the
`Theme` type is agreed. Spec §17 calls out "an inventory with hundreds of items and a
node-graph spell editor" as the hard cases. Don't build the node-graph editor (M3), but
the G2/G5 APIs must not rule one out.

**If it runs long** (VERIFICATION.md §4): "Descope *screens*, not *widgets*: M3's editors
need the virtualized list, text input, and focus navigation."

---

## WP H1 — Budgets

| | |
|---|---|
| Goal | Measure every SPEC.md §15 budget on the reference and medium-tier machines; met, or a written analysis per miss |
| Depends on | E4, E5, F5 (cold start with a save), H-LOD (view distance) |
| Owns | `crates/polytope-benches`, `BENCHMARKS.md` (tooling) |
| Team/model | 1 person, Sonnet 5.6 |

Budgets to measure (SPEC.md §15): generate one surface-intersecting section < 2 ms ·
mesh one section LOD 0 < 1 ms · edit → visible remesh on the first frame · sim tick
with walking + 1 edit < 5 ms · rehash after single-voxel edit < 0.2 ms · memory, full
bubble + LOD view < 1.5 GB (medium tier) · ≥ 60 fps at 1 km view distance (medium tier)
· cold start to walkable < 10 s (medium tier, SSD). Record the reference and
medium-tier machine specs at the top of the M1 section of `BENCHMARKS.md`, as M0 did.
"Badly missed budgets trigger review, not heroics."

## WP H2 — Long-run soak

Nightly job (`.github/workflows/nightly.yml`, owned by W7): generate, walk a scripted
path through **≥ 25 chunks**, perform **100,000** random edits (counter-derived from a
nightly seed, recorded), save, load, replay, compare roots. File an issue with the seed
on failure (copy the M0 fuzz job's issue step). **Blocker:** ≥ 25 chunks needs
multi-chunk edits and streaming (Q8). Today edits address a single chunk. **Taken
2026-12-28, not yet approved by the owner:** 25 separate worlds, each one distinct
`(seed, chunk)`, 4,000 accepted edits in each (`crates/polytope-worldtool/src/soak.rs`).
Acceptance: two weeks of nightly green.

## WP H3 — Fuzz

Nightly fuzz of edit sequences and canonical-form transitions: random write orders,
palette growth past bit-width boundaries and back, dense fallback past 4,096 values,
overwrite-and-restore, FillBox at and above `MAX_FILL_VOLUME`. Oracle: the canonical
encoding and hash equal a fresh write of the final content (VERIFICATION.md §1.1). Use
proptest with committed seeds per M0 practice, plus a time-boxed nightly sweep with
rotating seeds. Owner W1 (targets) and W7 (job). Acceptance: running, filing issues with
seeds on failure.

## WP T-SECTIONS — `worldtool sections --chunk K --dump`

Promised by `.claude/CLAUDE.md` ("canonical form inspection"). Prints, per stored
section, the index, representation (uniform/paletted/dense), palette, bit width, leaf
hash, and whether it equals the generated default. Useful for every gate diagnostic.
W1, Sonnet 5.6, ~1 day. Acceptance: dumps a save from the D5 session; a test checks the
output for a hand-built section.

## WP M1-CI — Push and get CI green

| | |
|---|---|
| Goal | Push the 92 unpushed commits; first green CI on lint + Linux/Windows/macOS; branch protection |
| Depends on | E5 and F4 verified (push a clean `master`) |
| Owns | `.github/workflows/` (W7) |
| Team/model | 1 person, Opus 5.6 for diagnosing any cross-platform divergence |

**Steps**

1. Push `master` to `origin`. Expect first-run YAML friction (`M0-COMPLETION.md` §5).
   Known risk: the save-gate YAML line breaks (ticket H-SAVEGATE-YAML).
2. Get every job green: `test` × 6, `fmt-clippy`, `crossplat`, `worldgen-gate`,
   `save-gate` × 3. **macOS has never run**: any divergence there is a red gate and
   becomes the only work (`.claude/CLAUDE.md`, "The gates").
3. Turn on branch protection requiring all jobs. From then on, push after every merge.
4. Close M0 deferral D1 (netsim audit) if M0 G2's three-platform fault reproduction
   passes, and fix its text (ROADMAP §7).
5. Start the counters: ≥ 10 consecutive green merges per gate (VERIFICATION.md §2), and
   14 nights of the M0 nightly (M0 criterion 15).
6. Run the deliberate-breakage demonstration for the worldgen and save gates on a
   throwaway branch, and keep the CI links as sign-off evidence.

**Acceptance**: all CI jobs green on `master` on GitHub; branch protection on; M0 sign-off
becomes possible (`M0-COMPLETION.md` §5 causes 1–3).

## WP M1-SIGNOFF — Exit

Walk VERIFICATION.md §2 line by line and §3's four sign-offs (engine lead,
infrastructure/CI owner, **a developer who did not write M1** following only the README,
presentation lead). Write `M1-COMPLETION.md` in the style of `M0-COMPLETION.md`
(DONE / BLOCKED-BY-TIME / BLOCKED-BY-INFRA / NOT DONE per line). Update the README:
title, M1 commands, Bevy pin text (Q13). Record named deferrals with owners (PLAN.md
"Named deferrals": seam blending → M7, Transvoxel → M10, Dual Contouring review → M5,
distant-edit multiplayer rule → M7). Owner: engine lead, with an Opus 5.6 verifier.

---

## Hardening tickets (queued findings)

Each ticket: **ID · severity · where · problem · fix direction · acceptance**. Severity
is the verifier's. All are W1 unless marked.

### H-D5-HANG — Unbounded load on a corrupt head (medium)
- **State**: in review, `fix/h-d5-hang-bounded-load`.
- **Where**: `crates/polytope-worldtool/src/persister.rs` `load_world_report`
  (`while world.tick() < last.tick { … }`, ~line 239), head record in
  `crates/polytope-store/src/record.rs` (`Head`, `last_tick`).
- **Problem**: `head.last.tick` comes from disk and bounds a tick loop. A corrupt or
  hostile head with `last_tick = u64::MAX` makes load spin through empty ticks for a
  very long time.
- **Fix**: bound the empty-tick advance by the last log record's tick plus a declared
  maximum gap (or require `last_tick` ≤ last record tick when the log is non-empty), and
  fail cleanly with a `PersistError` otherwise.
- **Accept**: a test with `last_tick = u64::MAX` returns an error in < 1 s; existing D4
  crash tests still pass.

### H-D5-UNTESTED — Save-gate checks M5/M6/M11 untested (medium)
- **State**: in review, `fix/h-d5-untested-gate-checks`. The D5 report with the labels is not in
  the repo, so every check was covered instead: 17 disabled one at a time, 16 make a test
  fail. The last is `run_session`'s own load-back check, which `verify` repeats on the
  export.
- **Where**: `crates/polytope-worldtool/src/save_gate.rs` and `save_gate/tests.rs`.
- **Problem**: the D5 verifier found that three of the save gate's checks (labelled
  M5, M6 and M11 in the verifier's report) have no test that makes them fire. Get the
  mapping from labels to checks from the D5 verification report before starting.
- **Fix**: a negative test per check that builds a deliberately wrong export/report and
  asserts the exact diagnostic.
- **Accept**: removing any one check makes a test fail (mutation-style).

### H-D5-THIN — Save session is thin (low)
- **State**: open. Needs the golden regenerated on the reference platform (Windows).
  `worldtool sections` confirms it: one stored section, one deposit counter.
- **Where**: `save_gate.rs` fixture session.
- **Problem**: the gate session edits about one section per chunk, so it misses
  multi-section snapshots, compaction across several sections and the deposit branch at
  scale.
- **Fix**: extend the session to several sections, a `FillBox` straddling sections, a
  deposit mined to exhaustion and at least one checkpoint with compaction. Regenerate
  `golden/save.txt` by procedure.
- **Accept**: the session's snapshot holds ≥ 8 sections and ≥ 1 deposit counter; the gate
  is green on three platforms.

### H-D5-SLOT — `slot_intact` vs `load_slot` tick check mismatch (medium)
- **State**: in review, `fix/h-d5-slot-one-predicate`. It was worse than filed: the mismatch made a
  checkpoint overwrite the good fallback slot.
- **Where**: `persister.rs` `slot_intact` (~line 381: checksum only) and `load_slot`
  (~line 101).
- **Problem**: `checkpoint` decides a slot is good by checksum alone, but loading also
  checks the tick, so a slot can be "intact" for checkpointing and rejected on load (or
  the reverse).
- **Fix**: one predicate, `slot_valid(slot, want)`, used by both, checking checksum,
  tick and root.
- **Accept**: a test where a slot has the right checksum and the wrong tick is treated
  the same way by checkpoint and load.

### H-D5-IMPORT — Import accepts other chunks' data (medium)
- **State**: in review, `fix/h-d5-import-expected-chunk`.
- **Where**: `save_gate.rs` `import` (~line 432).
- **Problem**: the strict importer validates magic, version, order and length, but not
  that every record belongs to the chunk being imported.
- **Fix**: pass the expected chunk id and reject mismatches.
- **Accept**: a test that splices another chunk's record into an export gets an error.

### H-MACOS-LAG — A real-time test fails on macOS release, and hides every gate (high, W7 + W3)
- **State**: in review, `fix/h-macos-lag-idle-control`.
- **Where**: `crates/polytope-benches/tests/bridge_realtime.rs`,
  `streaming_does_not_slow_the_sim`, the only failing test on that leg (run
  [52107299417](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52107299417)). The
  gate jobs need every leg, so they were skipped.
- **Cause**: the runner. With nothing to stream the sim is already 3 ticks late there (a
  3 ms sleep takes 20-75 ms), and streaming adds nothing (run
  [52118159980](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52118159980)). The
  limit was 2.
- **Fix**: compare with the idle lag measured just before. Unchanged on a machine that
  keeps time.
- **Accept**: `macos-15 / release` green, and the three gate jobs run and pass. **Open for
  W7**: should a wall-clock test on a shared runner be able to hold back the determinism
  gates at all?

### H-SAVEGATE-YAML — Save-gate workflow fragility (low, W7)
- **State**: in review, `fix/h-savegate-yaml`.
- **Where**: `.github/workflows/ci.yml` `save-gate` job (~lines 285–335).
- **Problem**: multi-line `run:` blocks with line breaks that may not survive the shell
  on every runner, and no guard that triples the check (every platform uploaded; every
  platform loaded every other; the comparison actually ran).
- **Fix**: use the same pattern as `worldgen-gate`: a "Guard -- every platform uploaded"
  step, `--expect-platforms 3`, `set -euo pipefail` (bash) on every leg including
  Windows (`shell: bash`).
- **Accept**: the first GitHub run is green; deleting one artifact makes it red with a
  clear message.

### H-TMP — Temporary `import.redb` left behind (low)
- **State**: in review, `fix/h-tmp-session-store-guard`.
- **Where**: `save_gate.rs` `load_export` (~line 523).
- **Fix**: use a temp dir guard that is removed on drop, including on error.
- **Accept**: after the gate, `work/` has no `import.redb`.

### H-D4-HEAD — Head record is a single point of failure (medium)
- **State**: in review, `fix/h-d4-head-copy`: two copies in one commit, and the load decides between
  them, so neither a sequence number nor a checksum was needed.
- **Where**: `polytope-store/src/record.rs` (`Head`), `persister.rs`.
- **Problem**: the two snapshot slots are redundant, but the head record that points at
  them is not. A torn or corrupt head loses the pointer to both good slots.
- **Fix (proposal)**: two head copies with a sequence number and checksum, written
  alternately; load picks the highest valid one; or recover by scanning both slots and
  taking the newest whose checksum and root verify.
- **Accept**: the D4 crash harness extended to corrupt the head at random; every load
  still matches the pre- or post-save state (PLAN.md D4).

### H-F2 — Client streaming gaps (medium, W2)
- **State**: done on `feat/e4-remesh-on-edit`. Sections more than two past the view are dropped (the
  bridge keeps no copies to drop); a headless 4 km walk stays bounded. Per-vertex
  normals from the density gradient were already in the mesher and in use.
- **Where**: `crates/polytope-client/src/world.rs`.
- **Problem**: sections are never unloaded (memory grows without limit as you walk);
  shading is flat.
- **Fix**: unload sections and meshes outside the view radius plus hysteresis; tell
  the bridge to drop its copies. Add per-vertex normals from the density gradient (in
  `polytope-mesh`, presentation) for basic shading. Keep a single directional light
  (SPEC.md §3: no GI).
- **Accept**: walking 4 km in a straight line keeps the loaded-section count bounded
  (logged); the SPEC.md §15 memory budget is measured in H1.

### H-F4-VIS — Placed blocks and mined pits hard to see (low, W2)
- **State**: half done on `feat/e4-remesh-on-edit`. A face now takes the material of
  its own voxel (triangles at a block's foot took the ground's), and materials 6 to 9
  have colours. **Open**: Surface Nets shrinks a lone placed or mined voxel to about a
  third of a metre, by averaging the edge crossings. Sharpening by density step was
  tried and removed: empty generated voxels have density 0, so 18% of the steps
  across natural ground are as steep as a placed block's. The fix needs the edited
  voxels named (the sim knows them; the bridge could send a mask). No screenshot: no
  GPU where this was written.
- **Where**: `crates/polytope-mesh/src/nets.rs` (material per vertex),
  `crates/polytope-client/src/world.rs` (`COLOURS`).
- **Problem**: probably the dominant-material rule from SPEC.md §9.2 averaging a single
  placed voxel into its neighbours, plus missing colours for placed materials.
- **Fix**: check the dominant-material choice for single-voxel features; give every
  picker material a distinct colour. Don't touch sim data.
- **Accept**: a screenshot test (`--screenshot`) of a placed block and a 1-voxel pit
  shows both clearly. Reviewed by the presentation lead.

### H-LOD — LOD read cost (medium, W2)
- **State**: option (a) done on `feat/e4-remesh-on-edit`: each section keeps its downsamples for levels
  2 to 5, bit-equal to the voxel-by-voxel field. The client draws LOD regions out to
  1 km (`--radius 32`, the default) and changes them all at once. 60 fps on the
  medium tier and the time and memory to load the view are **not measured** (H1).
- **Where**: `crates/polytope-bridge/src/present/lod.rs`, `crates/polytope-mesh/src/lod.rs`.
- **Problem**: building coarse LOD fields reads and downsamples many sections; E5
  recovered only 10–25% of the cost.
- **Fix options**: (a) a per-section downsample cache keyed by the section's canonical
  hash, so LOD k reuses LOD k−1 results; (b) rayon in `polytope-mesh`, which is
  presentation and allowed, but needs its dependency edge declared in the lint's graph
  (`xtask/src/lint.rs`) so it stays out of sim reach. Measure first. Note the existing
  `ponytail` marker in `mesh/src/lod.rs:131` (O(n²) per pass).
- **Accept**: 1 km view distance (PLAN.md E3) at ≥ 60 fps on the medium tier (SPEC.md
  §15), measured in H1.

### H-E3-HOLE — Remaining LOD hole on the course (low, W2)
- **State**: E5's snapped flaps had opened more holes than the one reported. Fixed on
  `feat/e4-remesh-on-edit`: `lod_camera_sweep` (60 cameras a world, 300 rays each) covers it; see
  `add_skirts` for what a flap does now. **Open**: a feature thinner than a coarse
  voxel that the coarse side lost altogether leaves its cut end open. On the course,
  camera [233.25973832581204, 303.0, 464.8583364026232] to [384.0, 328.0, 470.0]
  looks into the 6 m shelf that way. Fix: cap such ends, or Transvoxel stitching.
  `SWEEP=240` finds 6 more: 5 on terrain seed 7 (one: camera
  [147.93736251303994, 528.0, 957.3680479617201] to [0.0, 565.0, 1073.0]) and 1 on
  seed 42 (camera [359.40982672637097, 520.0, 878.4711618247328] to
  [320.0, 526.0, 864.0]).
- Filed by E5's verifier if not fixed there. Accept: the camera sweep from VERIFICATION.md
  §1.7 shows no holes.

### H-C8 — Worldgen gate gaps (medium, W1 + W7)
- **State**: (2) is covered: `round_half_even_ties_go_to_even` and
  `quantize_clamps_and_puts_the_surface_on_128` in `density/tests.rs`. (1) the x seam is in
  the gate set (chunks 0 and 3), the z seam (12↔0) is not and would change the golden; both are covered
  by `wraps_across_the_world_seam`, same file. (3)
  and (4) wait for a green macOS release leg.
- **Problem**: gaps found when C8 was verified. Check and close each: (1) the gate set
  doesn't include a chunk across the wrap seam (chunks 3↔0, 12↔0 per `layout.rs`);
  (2) no quantization-tie case (VERIFICATION.md §1.3); (3) the deliberate-perturbation
  test has to be seen failing in **CI**, not only locally; (4) the golden must be
  cross-checked on macOS for the first time.
- **Accept**: each item has a test or a CI run link; VERIFICATION.md §1.3 rows all have
  named tests.

### H-SINK — Player visibly sinks into terrain (medium, W3 + W2)
- **Where**: `crates/polytope-sim-core/src/player/mod.rs` (swept AABB against the density
  field), `crates/polytope-mesh/src/nets.rs` (surface at density 128),
  `crates/polytope-client/src/camera.rs` (eye height).
- **Problem**: the owner sees the player sinking. Likely causes, to check in this order:
  (1) the scaffold treats voxels as solid by a threshold or occupancy rule that doesn't
  match the drawn isosurface at 128, so on slopes the drawn surface sits above the
  collision surface; (2) the camera eye offset or the entity marker origin is applied
  from the wrong point of the AABB; (3) interpolation between ticks lags on step-ups.
- **Fix direction (owner: proven game techniques, game-grade tolerance)**: make the
  scaffold's ground contact follow the density isosurface (interpolate density between
  voxel centres along the vertical, as Surface Nets does) and snap to it within a small
  tolerance, keeping the AABB and step-up. Keep it simple and in the sim (strict f64).
  The proper capsule controller comes at M2 (`later-milestones.md` M2-PLAYER); don't
  grow the scaffold past ~400 lines for this.
- **Accept**: walking the C5 test terrain, the feet/eye stay within 5 cm (proposal) of the
  rendered surface on flat ground and slopes up to the step height, measured by a
  headless test that compares the player's ground height with the mesher's surface at
  the same x/z; player position still replays identically (edit-replay gate).

### H-SCAFFOLD — Scaffold size (low, W3)
- Keep `crates/polytope-sim-core/src/player/mod.rs` under ~400 lines (PLAN.md F3) after
  F4. If it's over, move pure helpers into `player/` submodules or delete features;
  don't grow it. Make sure the module docs say "replaced at M2" (VERIFICATION.md §2
  "clearly marked").

### H-SPEC — Spec gaps needing owner sign-off (engine lead)
- Decide or confirm Q1–Q13 (ROADMAP §7) and fix the document inconsistencies listed
  there. Most urgent: **Q8** (multi-chunk edit addressing, before F6 freezes a golden)
  and **Q11** (fluids, before the M2 kit is written).
