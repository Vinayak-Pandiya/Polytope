# polytope-worldtool

World tooling CLI (classed sim: full determinism lint, no external dependencies).

```bash
worldtool gen    --seed 42 --chunk 0 --out chunk0.root   # one chunk: root + all 32,768 leaves
worldtool gate   --out-dir DIR [--golden-out FILE]       # the fixed gate set (seed 42, chunks 0, 3, 5)
worldtool verify --dir DIR --expect-platforms 3 --golden # compare platforms and the golden roots
worldtool replay --log FILE [--out FILE] [--verify]      # replay a session's input log headless
worldtool replay --verify --dir DIR --expect-platforms 3 --golden # compare platforms' replays and the golden
worldtool sections --save save.ptsave --chunk 0 --dump   # canonical form of every stored section
worldtool fuzz --from 0 --count 64                      # edits and canonical form against a model (src/fuzz.rs)
worldtool soak --seed 42 --out-dir DIR                  # 25 chunks, 100,000 edits, save, load, replay (src/soak.rs)
```

Chunk `k` of the initial world is `polytope_worldgen::layout::initial_chunk(seed, k)`
(4 x 4 torus, period 4096 m, v3 reference params). The gate set covers chunk 0 and 3
(neighbours across the x wrap seam), and 5 (interior). File format: `src/gate.rs`.

## The worldgen gate (PLAN.md C8)

Each CI platform runs `gate` in release and uploads the files; the `worldgen-gate` job
downloads all three and runs `verify --expect-platforms 3 --golden`. `verify` fails if
any platform is missing, any root differs between platforms, or any root differs from
`golden/roots.txt`. A disagreement names the chunk and the first divergent section
`(x, y, z)` in scan order. The gate is blocking: a red gate is the only work that happens.

The release test `golden_roots_match` also regenerates the set and compares it with the
golden (ignored in debug builds; `cargo test --release -p polytope-worldtool`).

## Regenerating the golden roots

Only when worldgen output is *meant* to change (a new stack version, a noise change that
was reviewed as a world change). Never to make a red gate green: if platforms disagree,
that is a determinism bug, not a stale golden.

1. On the reference platform (x86_64 Windows, the project's pinned toolchain), from a
   clean tree: `cargo run --release --locked -p polytope-worldtool -- gate --out-dir <tmp> --golden-out crates/polytope-worldtool/golden/roots.txt`
2. Run it a second time into another directory and `verify` the two as 2 platforms.
3. Commit `golden/roots.txt` with the change that caused it; the commit message says why.
   CI then cross-checks all three platforms against it.

## The save/load gate (PLAN.md D5)

```bash
worldtool save-gate   --out-dir DIR [--golden-out FILE]   # run the fixed session, write save.ptsave + save-report.txt
worldtool save-verify --dir DIR --expect-platforms 3 --golden
```

`save-gate` runs a fixed session (seed 42, chunk 0, 240 ticks, mining and voxel edits plus
entity churn, checkpoints every 64 ticks, so the save has both snapshot slots, a trimmed
log and an un-checkpointed tail) through the real persister into redb, then exports the
store's records as a canonical file (`save.ptsave`: opaque records in declared key order;
format in `src/save_gate.rs`) and writes the per-tick roots. A redb file is not used as the
artifact because its bytes are the engine's private page layout, not defined by the
records; the records are canonical, so the export is byte-identical for identical
sessions. It takes about 10 s in release.

CI: each platform's release leg uploads `save-<triple>`; the `save-gate` job then runs on
all three platforms, each downloading all three saves and running `save-verify`, which
requires identical reports (naming the first divergent tick), identical export bytes, and
for every platform's export: import into a fresh redb on the verifying platform, `load`
to the last tick without falling back, and the recorded chunk and state roots. With
`--golden` the report must equal `golden/save.txt`.

### Regenerating `golden/save.txt`

Only when the session's roots are *meant* to change (worldgen or sim change, record format
version bump, session edited). Never to turn a red gate green.

1. On the reference platform, from a clean tree: `cargo run --release --locked -p polytope-worldtool -- save-gate --out-dir <tmp> --golden-out crates/polytope-worldtool/golden/save.txt`
2. Run it again into another directory; `save-verify --dir <parent> --expect-platforms 2` must pass (it compares both runs).
3. Commit `golden/save.txt` with the causing change and say why. Rebuild first: the golden is compiled in.

## The edit-replay gate (PLAN.md F6)

`golden/edit_replay.log` is the reference session: the inputs the sim applied on each
tick, and the seed, chunk, descriptor and spawn they apply to. It is **scripted, not
recorded from play**: `crates/polytope-bridge/tests/scripted_session.rs` drives the real
bridge with an injected clock through walking, flying, jumping, mining (a deposit
included), placing, `FillBox` and every rejection a client can cause, out-of-reach edits
sent straight to the bridge among them. The format is in `src/replay.rs`.

Each CI platform's release leg replays the log and uploads `edit-replay-<triple>`; the
`edit-replay-gate` job requires every tick's world root and rejections to be the same on
all three and equal to `golden/edit_replay.txt`. A failure names the first divergent tick,
the first divergent section `(x, y, z)` and the platforms on each side. The release test
`golden_session_matches` replays it too, and `scripted_session_is_the_committed_log_...`
checks that this build's bridge still produces the committed log and the replay's roots.

What it caught when the sim was broken on purpose (2026-12-28): a `FillBox` that misses
one plane, on Windows only, in CI
([run 52178088770](https://github.com/Vinayak-Pandiya/Polytope/actions/runs/52178088770):
tick 573, section (16, 15, 18)), and gravity one ulp off (tick 0, the player; no section
differs). What passed, because it changes no state in this session: `FillBox` writing its
box in another order (one value everywhere, and the hash is of the canonical form), and
the step height one ulp off either way (feet land on whole voxels).

A session of your own: run the client with `--record FILE.log` (a new world, not a loaded
save; the file must not exist), play, quit, then `replay --log FILE.log --verify`, which
replays it twice. A log is refused if the client was killed before it could end it.

### Regenerating the edit-replay golden

Only when the session's roots are *meant* to change (worldgen, sim or input format change,
script edited). Never to turn a red gate green.

1. From a clean tree: `cargo test --release --locked -p polytope-bridge --test scripted_session`.
   If the log changed, the test fails and names the new one: copy it to `golden/edit_replay.log`.
2. `cargo run --release --locked -p polytope-worldtool -- replay --log crates/polytope-worldtool/golden/edit_replay.log --out <tmp>/a/edit-replay.trace --golden-out crates/polytope-worldtool/golden/edit_replay.txt`
3. Again with `--out <tmp>/b/edit-replay.trace` and no `--golden-out`; then
   `replay --verify --dir <tmp> --expect-platforms 2 --golden` must pass.
4. Commit both with the causing change and say why.

The reference platform is x86_64 Windows, as for the other goldens. The first edit-replay
golden (2026-12-28) was generated on x86_64 Linux instead, because the machine it was made
on cannot build for Windows; the gate compares Windows and macOS with it on every push.
