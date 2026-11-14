# CLAUDE.md — Polytope M1 Voxel World

Operating instructions for Claude Code on this repository. Read `PROJECT.md` for where
the project is going, `SPEC.md` for what M1 builds, `PLAN.md` for the ordered tasks, and
`VERIFICATION.md` for when it's done.

M0's `CLAUDE.md` still applies in full to every sim crate. This file adds to it; it does
not replace it.

## What this milestone is

A deterministic, canonically hashed, persistent voxel world with a single-player Bevy
client on top. The client is a guest; the world is the product.

The central discipline of M1: **the presentation stack must never contaminate sim
state.** Bevy is very good at making everything feel like it belongs in its ECS. None of
the world does.

## Commands

```bash
cargo test --workspace --locked
cargo test --workspace --locked --release
cargo xtask lint-determinism
cargo xtask preflight                         # RUSTFLAGS / env / toolchain checks, run locally
cargo run -p polytope-client --release        # single-player client
cargo run -p polytope-client --release -- --seed 42 --save saves/dev
cargo run -p polytope-worldtool -- gen --seed 42 --chunk 0 --out chunk0.root
cargo run -p polytope-worldtool -- replay --log edits.log --verify
cargo run -p polytope-worldtool -- sections --chunk 0 --dump   # canonical form inspection
cargo xtask crossplat-verify                  # worldgen + edit-replay roots, three platforms
```

## Crate classes — know which one you're in

| Class | Crates | Rules |
|---|---|---|
| **Sim** | fixed, field, rng, sim-core, voxel, worldgen | Full M0 invariants. `no_std` (+alloc). Lint enforced. |
| **Determinism-relevant** | netsim, store | May use std. Output must be reproducible across platforms. |
| **Boundary** | bridge | The *only* crate depending on both sim and presentation. |
| **Presentation** | mesh, ui, client | Floats, SIMD, parallelism, Bevy — anything. Never authoritative. |

Before editing a file, know which class its crate is in. Most mistakes in M1 will be
presentation habits applied to sim code.

## Invariants added by M1

In addition to M0's eight:

9. **Sim state never lives in Bevy's ECS.** Not voxels, not deposits, not player
   position. Bevy components may hold *copies* for rendering, received from the bridge.
10. **Hash and persist canonical form only.** Never hash or serialize a section's
    working encoding. Canonicalize first (`SPEC.md` §6.3).
11. **Edits enter the sim only through the input log**, as coordinates — never as rays,
    never as `f32`, never by a presentation system reaching into sim storage.
12. **Collision will derive from the voxel field, never the render mesh.** Nothing in M1
    may make the render mesh an input to sim logic, including the kinematic scaffold.
13. **Worldgen is sim code.** Every noise function, density stage, and deposit rule is
    subject to the full lint. No third-party noise crates in sim crates.
14. **Worldgen is `f(descriptor, section_index)`**, never `f(chunk_coordinates)`.
    Descriptors are immutable once a chunk exists.
15. **"Chunk" means 1024 m.** The 32 m unit is a **section**. In code, docs, and commits.
16. **No serde derives on anything hashed or persisted as sim state.** Hand-written
    canonical encoding with a format version.

## The gates

Two new cross-platform gates join M0's, and inherit its status: **if a gate goes red,
fixing it is the only work that happens.**

- **Worldgen gate:** generating a fixed set of chunks from a fixed seed produces
  bit-identical chunk roots on all three platforms.
- **Edit-replay gate:** a recorded session of walking and editing replays to
  bit-identical per-tick world roots on all three platforms.

The M0 gates (fixed-point and strict-`f64` testsim) stay live. M1 must not break them.

## Working style

- **Test canonical form adversarially.** Build the same section by different write
  orders and assert one hash. This is the bug class M1 is most likely to ship.
- **Golden roots over golden bytes.** Worldgen tests compare chunk roots from checked-in
  reference files generated on the reference platform, then cross-checked on all three.
  Regenerate golden roots only via the documented procedure, never ad hoc.
- **Measure before optimizing.** Budgets are in `SPEC.md` §15. Meshing and worldgen are
  where the temptation to optimize early is strongest.
- **Keep the scaffold small.** The kinematic controller is replaced at M2. If it passes
  ~400 lines, something is growing that shouldn't.
- **Keep presentation dumb.** If a presentation system needs to know something about sim
  rules, the bridge should hand it the answer, not the rule.

## Specific traps

- **Palette order.** A palette in insertion order hashes differently from the same
  voxels written in a different order. Always canonicalize before hashing.
- **Uniform sections.** A one-entry palette and a uniform section are the same voxels and
  must have the same canonical encoding. Always collapse to uniform.
- **Unedited sections.** They are not stored and not individually hashed; their leaf is
  the *generated* hash, computed on demand and cached. Do not store generated sections to
  "simplify" — it inflates saves and breaks the procedural-base design.
- **Periodic noise.** Horizontal noise wraps with the world's period. Test the wrap seam
  explicitly; a non-periodic sample there tears terrain in a place nobody looks until
  launch.
- **Bevy's `Time`.** Never use it to drive the sim. The sim has its own fixed 30 Hz
  clock on its own thread.
- **`f32` creeping into input.** Targeting uses `f32` raycasts. The resulting coordinate
  must be an integer voxel position before it becomes an `InputCommand`.
- **Rayon in meshing is fine; rayon anywhere reachable from sim crates is not.** The lint
  checks the dependency graph, but think about it before adding the dependency.
- **redb iteration order.** Irrelevant as long as the store holds opaque bytes and sim
  state is reconstructed in canonical order. It becomes relevant the moment someone
  iterates the store to rebuild sim state — iterate by declared key order only.

## Out of scope

Physics, Rapier, creatures, crystals, inventory, authority, prefabs, combat, networking,
multiplayer, chunk authorities, proofs, ecosystem, global illumination, biome content,
node-graph editors. `PROJECT.md` §4 has the full list. If you are building one of these,
stop and ask.

## If a task seems to require breaking an invariant

Stop and say so. It is a specification problem, not an implementation problem, and it is
far cheaper to fix in `SPEC.md` than in the codebase.
