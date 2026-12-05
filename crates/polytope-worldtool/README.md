# polytope-worldtool

World tooling CLI (classed sim: full determinism lint, no external dependencies).

```bash
worldtool gen    --seed 42 --chunk 0 --out chunk0.root   # one chunk: root + all 32,768 leaves
worldtool gate   --out-dir DIR [--golden-out FILE]       # the fixed gate set (seed 42, chunks 0, 3, 5)
worldtool verify --dir DIR --expect-platforms 3 --golden # compare platforms and the golden roots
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
