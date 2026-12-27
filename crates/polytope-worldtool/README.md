# polytope-worldtool

World tooling CLI (classed sim: full determinism lint, no external dependencies).

```bash
worldtool gen    --seed 42 --chunk 0 --out chunk0.root   # one chunk: root + all 32,768 leaves
worldtool gate   --out-dir DIR [--golden-out FILE]       # the fixed gate set (seed 42, chunks 0, 3, 5)
worldtool verify --dir DIR --expect-platforms 3 --golden # compare platforms and the golden roots
worldtool sections --save save.ptsave --chunk 0 --dump   # canonical form of every stored section
worldtool fuzz --from 0 --count 64                      # edits and canonical form against a model (src/fuzz.rs)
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
