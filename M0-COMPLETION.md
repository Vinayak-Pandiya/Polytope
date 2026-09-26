# Polytope M0 — Completion Record

**Status: engineering complete, NOT signed off.**
Branch `m0-phase-e`, HEAD `aab249a`. Compiled 2026-09-26.

This is the closing record for M0, written for the reviewer `VERIFICATION.md` §3 calls
"a developer who did not write M0". It is deliberately unflattering where the evidence
is thin. Every DONE below was verified by running the thing, not by reading a summary.

**The M0 milestone documents are archived at `claude.m0/`.** `.claude/` now holds the M1
kit. The four documents that matter — `CLAUDE.md`, `PLAN.md`, `SPEC.md`,
`VERIFICATION.md` — were verified byte-identical to their versions at git HEAD before
the swap.

---

## 1. Headline

| | |
|---|---|
| Phases complete | A, B, C, D, E, F, G, H — all eight |
| Tests | **180**, 0 failures, debug **and** release |
| Platforms verified | Windows MSVC, Linux glibc, Linux musl, aarch64-linux |
| Gates | `fmt` · `clippy -D warnings` · `lint-determinism` · `preflight` — all exit 0 |
| Exit criteria tickable | **0 of 18** |

The gap between "everything is green" and "zero checkboxes tickable" is the whole point
of this document. It has one dominant cause, stated in §5.

---

## 2. Exit criteria — every "Must be true" line

Status vocabulary: **DONE** (evidence exists and was re-run) · **BLOCKED-BY-TIME**
(needs calendar time) · **BLOCKED-BY-INFRA** (needs a live repository/CI) · **NOT DONE**
(engineering remains).

### 1. Three-platform bit-identical replay green in CI, both variants, 10 consecutive merges
**BLOCKED-BY-INFRA.** `git remote -v` is empty. No CI run has ever occurred; zero merges
observed. The *mechanism* exists and is complete: `.github/workflows/ci.yml` records and
traces both variants on three platforms and uploads six artifacts;
`cargo xtask crossplat-verify --dir artifacts --expect-platforms 3` compares them.

What is proven without CI: the committed E1/E1b digests hold on four platforms in Docker,
debug and release. **Docker is not the CI matrix** — it is x86-64 Linux plus an emulated
aarch64, and it covers neither macOS nor GitHub's runner images.

### 2. Comparison job blocks merge, observed rejecting a deliberately-broken build
**BLOCKED-BY-INFRA** for the blocking half — branch protection is server-side and there is
no server. Requirements are written down in `claude.m0/CLAUDE.md` § "It must block merge".

The rejection half is **DONE and demonstrated on real artifacts**: a platform rebuilt with
its broadphase neighbourhood narrowed by one column produced tick 7, a two-against-one
platform split, and entities 444 and 445 with both digests.

### 3. Divergence diagnostics name the first divergent tick and the differing entities
**DONE.** `crossplat-verify` names the tick, groups platforms by root, lists differing
entity IDs with both digests, and diffs the environment fingerprints.
Tests: `a_perturbed_platform_is_named_with_its_tick_and_entities`,
`a_wide_divergence_reports_its_size_and_truncates_the_list`,
`a_root_only_divergence_is_called_out` (xtask 24 tests).

Caveat worth knowing: this was **not** true until `aab249a`. The gate compared roots only
while its docs said "byte for byte" — see Defect 13.

### 4. Transcendentals ≤ 2 ULP and bit-identical across three platforms
**Half DONE, half BLOCKED-BY-INFRA.**
ULP half DONE: `polytope-fixed` 37 tests, `polytope-f64` 12 + golden vectors. Measured
0 ULP everywhere except `atan2` at 1. Independently re-derived earlier in this project
with an mpmath oracle over 120,000 inputs — 40× the committed sample.
Cross-platform half: same Docker-not-CI caveat as criterion 1.

### 5. `f64` permitted-operation list documented; no NaN or infinity from `polytope-f64`
**DONE.** List is in `polytope-f64`'s crate docs and `claude.m0/SPEC.md` §4.5.
Test: `no_output_is_nan_or_infinite` (`crates/polytope-f64/src/golden.rs:186`) over every
reference row. Lint enforcement: `strict_f64_permits_sqrt_and_nothing_else`.

### 6. Benchmarks exist; §9 verdict written down including analysis for misses
**DONE.** `BENCHMARKS.md`. `Fx` multiply 3.7× (met); transcendentals 7.1–51.9× (missed,
analysed, with the recommendation not to revise the fixed-point approach); testsim tick
rate 2,479/s (E1) and 2,786/s (E1b) against a floor of 1,000 (met).

### 7. Lint has a positive and negative fixture per rule, blocks merge, no `allow` silences it
**Mostly DONE, blocking half BLOCKED-BY-INFRA.**
Fixtures: 8 rules × 2, checked by `every_rule_classifies_its_fixtures`.
No-`allow`: `allow_attributes_do_not_suppress` — the visitor never reads attributes, so
suppression is structurally impossible rather than merely absent. The only `#[allow]`
occurrences in the workspace are inside that test's own input string and in `xtask/fixtures/`,
which is the intent.
Blocking: needs branch protection.

### 8. Transitive dependency audit: no `mul_add`, no libm in any sim-crate path
**NOT DONE.** The audit exits 0, but `polytope-netsim` is *excluded* from it under
deferral D1. `VERIFICATION.md` §2.1 says "Nothing here may still be open at M0 exit", so
a green audit is not the same as this criterion being met. See §6.

### 9. `polytope-fixed`/`polytope-field` depend on nothing; no BLAKE3 below `polytope-sim-core`
**DONE.** Enforced, not reviewed: `ALLOWED_EXTERNAL_DEPS` pins the exact external set per
foundation crate and the lint fails on any addition. `cargo tree` confirms both resolve to
zero dependencies.

### 10. `polytope-field` matches Plonky2 on every committed golden vector
**DONE.** Verified against real `plonky2 1.1.0` / `plonky2_field 1.0.0` on the oracle
crate's own pinned nightly: 200,000 field operations (including `reduce128`'s borrow
branch), 5,000 permutations, sponge lengths 0–39. The oracle is correctly excluded from
the workspace, so Plonky2 never enters the engine's lockfile or CI.

### 11. Canonical hashing insertion-order independent, field-order stable, tree-shaped
**DONE on one platform**; the criterion's own text already concedes the cross-platform
half waits on CI. Tests: `inclusion_proofs_verify_against_the_live_root`,
`population_churn_keeps_proofs_verifiable` (reaches the odd-node carry-up),
`every_field_reaches_the_leaf`.

### 12. Entity IDs and generations reproducible from the log; no stale-generation reuse
**DONE.** `the_scenario_exercises_every_event` asserts every event names an index below
`BODY_COUNT` at generation 1; `polytope-sim-core`'s own allocator tests cover exhaustion
and retirement.

### 13. PRNG exposes two derivation paths with the class in the purpose tag
**Half DONE, half BLOCKED-BY-INFRA.** Both paths implemented, greppable
(`Purpose::provable` / `Purpose::bulk`), and exercised inside a tick — the Provable path
resolves a spawned body's radius through Poseidon. Bit-identical across four platforms in
Docker; the CI-matrix half is unproven.

### 14. Network harness deterministic per seed across all fault classes and platforms
**NOT DONE.** Per-seed determinism is genuinely well tested (23 tests). The
cross-platform half rests on committed digests running in a matrix that has never run.

Read Defect 8 before accepting this one. As recently as `cf86e04` the containment proof
could be made vacuous with the whole suite green; that is fixed at `3e9659b`, but it is
the second time this specific claim needed rescuing.

### 15. Nightly long-run and fuzz clean for at least two weeks
**BLOCKED-BY-TIME.** `.github/workflows/nightly.yml` was added today. Age: 0 of 14 days.
The jobs themselves are verified to work: the million-tick long run completed in
**10m53s** (Windows) and **10m54s** (Linux) with no findings, both variants.

### 16. Toolchain pinned exactly; upgrade procedure documented
**DONE.** `rust-toolchain.toml` pins channel `1.95.0` with targets deliberately unlisted.
Procedure at `README.md` §"Toolchain upgrades", and it requires a full cross-platform
replay verification before merge.

### 17. Performance budget met, or written analysis of the shortfall
**DONE.** `BENCHMARKS.md`, as criterion 6.

### 18. Both debug and release profiles pass the full suite
**DONE.** 180 tests, 0 failures, both profiles, on Windows MSVC, Linux glibc and Linux
musl; aarch64 verified on the previous commit. Re-run multiple times with no flakiness
observed.

### Tally

| Status | Count |
|---|---|
| DONE | 9 |
| Partly done (one half blocked by infrastructure) | 3 |
| BLOCKED-BY-INFRA | 3 |
| BLOCKED-BY-TIME | 1 |
| NOT DONE | 2 |
| **Tickable today** | **0 of 18** |

A criterion with one half unproven is not tickable. That is why the tickable count is
zero despite nine being substantively DONE.

---

## 3. What was built

| Phase | Deliverable | Tests |
|---|---|---|
| **A** | Workspace, pinned toolchain, codegen policy (`-Ctarget-cpu` per target, no `[build]` rustflags), 6-job CI matrix | — |
| **B** | `xtask lint-determinism`: syn AST rules, per-crate policy classes, transitive dependency audit at symbol level | 24 (xtask) |
| **C** | `polytope-fixed` (`Fx`/`FxSmall`/`FxAng`, CORDIC and polynomial transcendentals), `polytope-field` (Goldilocks + Poseidon transcribed from Plonky2), `polytope-rng` (two derivation paths), `polytope-f64` (strict-IEEE transcendentals), benchmarks | 37 + 4 + 9 + 12 |
| **D** | `polytope-sim-core`: stable-ID entity storage, tree-shaped canonical hashing with inclusion proofs, 30 Hz tick loop, record/replay | 20 |
| **E** | `polytope-testsim`: one generic solver compiled twice — E1 fixed-point and E1b strict-`f64` — plus the `record`/`replay --verify`/`hashes` CLI | 38 + 8 CLI |
| **F** | Cross-platform gate: per-platform trace artifacts, `crossplat-verify`, blocking-gate documentation | (in xtask) |
| **G** | `polytope-netsim`: turmoil virtual clock, counter-derived fault schedule, five scenarios with committed digests | 23 |
| **H** | `fuzz` subcommand sweeping seeds through record/replay for both variants; nightly workflow with issue filing; million-tick long run | (in testsim) |

E1 is 478 code lines; E1b adds 76. Both are well under the ~1000-line budget because
`sim.rs` is compiled twice rather than written twice — which is also what makes E1b's
"only the numeric type differs" true by construction rather than by review.

---

## 4. Defect register

Every defect found during the closing session, with its disposition. All fixes were
verified present in the working tree, and each was verified by **re-running the mutation
that found it**.

| # | Phase | Defect | Found by | Fixed in |
|---|---|---|---|---|
| 1 | F | **E1b was not gated at all.** `record` defaults to the fixed variant, so the gate covered E1 on three platforms and E1b on none — contradicting exit criterion 1 and E1b's own acceptance | Self-review | `745735d` |
| 2 | F | **A real divergence was reported as a workflow mistake.** Log identity fingerprinted the recorded hash *stream*, so platforms that genuinely diverged got different log IDs and the gate said "came from different recordings", naming no tick and no entity | Self-review | `745735d` |
| 3 | F | **Duplicate artifacts passed as distinct platforms.** Three copies of one trace reported "3 platform(s) agree" and exited 0; the CI file-count guard agreed | Self-review | `745735d` |
| 4 | G | **CRITICAL — netsim transcripts depended on `rand_distr::Exp<f64>` and rand's non-portable `SmallRng`**, via an *omitted* `set_link_latency` call, while the crate's docs asserted the opposite. Verbatim the mechanism D1 says cannot be trusted | QA mutation (39 run) | `cf86e04` |
| 5 | G | **`hold`/`release` never reordered anything** — turmoil's hold is link-wide and releases FIFO, so it only ever delayed | Chasing #6 | `cf86e04` (deleted) |
| 6 | G | **The reordering test could not fail** — inversions were counted over a canonically *sorted* transcript, so it measured commitment byte order, a coin flip | QA mutation | `cf86e04` |
| 7 | G | G2's "different seeds produce different patterns" was carried by one fault class alone | QA mutation | `cf86e04` |
| 8 | H | **The long run's population grew without bound.** Despawns name slot *n* at generation 1, so they became permanent no-ops once slots were recycled while spawns continued forever. 512 → 907 entities by tick 80,000; the million-tick run took **7+ hours of CPU** instead of 11 minutes | The long run itself, first execution | `cf86e04` |
| 9 | post-QA | **CRITICAL — the turmoil-seed invariance proof could pass with the seed discarded.** The single guard behind D1's containment argument; replacing `.rng_seed(turmoil_seed)` with an expression that consumes and discards it left 22/22 green and clippy clean | QA mutation, reproduced | `3e9659b` |
| 10 | post-QA | **The f64 half of the nightly fuzz was one token wide.** Pointing the `StrictF64` arm at `Fx` left everything green; the guard was an assertion on `ALL_VARIANTS.len()` | QA mutation | `3e9659b` |
| 11 | post-QA | **Nothing asserted the deferrals were printed.** Emptying `report_deferrals` left the lint entirely silent and 20/20 green — the `VERIFICATION.md` §2.1 promise was unenforced one commit after being written | QA mutation | `3e9659b` |
| 12 | post-QA | Two hand-copied scenario lists in netsim; a seventh scenario could have opted out of the containment check silently | QA review | `3e9659b` |
| 13 | post-QA | **`crossplat-verify` compared roots only despite claiming "byte for byte".** One flipped byte inside a per-entity digest of a real artifact produced "3 platform(s) agree" and exit 0 | QA attack on real artifacts | `aab249a` |
| 14 | post-QA | `SPAWN_WINDOW` unpinned — both population tests derived bounds from the constant, so raising it 20k → 100k stayed green while re-introducing a 24× regression | QA mutation | `aab249a` |
| 15 | post-QA | The fuzz's saturation check was untested — `is_saturated() && false` left the suite green. The same gap one layer *up* from one mutation testing had already found one layer down | QA mutation | `aab249a` |

### The pattern worth carrying forward

Eleven of these fifteen were found by **attacking a guard**, not by reading code and not
by running the suite. In every case the suite was green and a documented claim was false.
Three distinct classes recur:

- **An omission is not a call site.** Defects 4 and 13. Rules that target operations
  (`FORBIDDEN_APIS`, the libm denylist) are structurally blind to a missing call. Both
  the worst defects in this milestone were omissions.
- **A guard with no positive control proves nothing.** Defects 9, 10, 11, 15. Each was a
  single assertion that passed just as happily when the thing it guarded was removed.
- **Tests that scale with the constant they pin.** Defect 14.

A separate operational note: during this session **four separate mutation attempts were
silently inert** — a counter shifted right by 20 that never reached 2²⁰, a boundary that
was not a spawn tick, a deleted line whose sentinel covered it. Each would have been
recorded as "not caught" without verification. **Verify a mutation changes behaviour
before concluding a test failed to catch it.**

---

## 5. What blocks sign-off

### Cause 1 — there is no git remote (dominant)

`git remote -v` is empty. No workflow in `.github/` has ever executed. This single fact
blocks, directly or indirectly:

- criterion 1 (green in CI, 10 consecutive merges)
- criterion 2 (blocks merge)
- the cross-platform half of criteria 4, 11, 13
- criterion 14 (netsim across platforms)
- criterion 15 (two weeks of nightlies)
- deferral D1's closing condition
- all three §3 signatures

**Unblocked by:** pushing to a remote, running CI once, and confirming the six-artifact
upload and the comparison job behave as written. Nothing in the workflows has ever been
executed by GitHub Actions — expect first-run YAML friction, not a determinism problem.

### Cause 2 — calendar time

Criterion 15 needs 14 nights. Criterion 1 needs 10 merges. Neither can be compressed.

### Cause 3 — human sign-off

`VERIFICATION.md` §3 requires three signatures. The third — "a developer who did not
write M0 reproduced the cross-platform replay from a clean checkout following only the
README" — is the one §3 says "matters more than it looks", and it is currently
impossible: there is no cross-platform replay to reproduce. It becomes available the day
after Cause 1 clears.

### Cause 4 — deferral D1 (see §6)

### Not blocking, but honest

Every cross-platform result in this document was measured in **Docker on one machine**:
Linux glibc, Linux musl, and aarch64 under emulation, plus the Windows host. That is
genuinely four targets across two architectures and three libc implementations, and it is
strong evidence. It is **not** the CI matrix, and it does not include macOS at all.

---

## 6. Deferrals

### D1 — `polytope-netsim` excluded from the dependency audit
**OPEN.** Owner: engine lead. Closes when PLAN.md G2 passes on all three platforms.

The audit reports 83 platform-libm call sites in netsim's dependency closure, all arriving
through turmoil. §2.1's argument — that G2's cross-platform fault-pattern reproduction is
strictly stronger evidence than a static scan — is sound, and containment is now genuinely
by construction: the fault schedule is counter-derived from `SimRng`, the turmoil denylist
covers the entry points that would hand scheduling to turmoil's RNG, and
`turmoil_rng_does_not_reach_the_transcript` proves the sampler is off the delivery path.

Two things block closing it:
1. The proof has never run on three platforms (Cause 1).
2. Recommended before the gate runs, not after: the containment proof needed a positive
   control added at `3e9659b` after QA showed it could pass vacuously. It now has one
   (`the_turmoil_seed_really_reaches_turmoil`), and the scenario list is derived from
   `SCENARIOS` rather than duplicated. Both landed; a reviewer should confirm they are
   still present when CI first goes green.

### D2 — the 20%-regression gate on benchmarks is not wired
**OPEN.** Owner: infrastructure / CI owner. Closes when a nightly benchmark job compares
against committed baselines. Unchanged this session except that the lint now actually
prints it — it did not before, which was precisely the failure §2.1 exists to prevent.

Both deferrals now print on every `cargo xtask lint-determinism` run, on every platform,
and `every_deferral_is_printed` asserts it.

---

## 7. Carry-forward to M1

### 7.1 The lint will reject M1's first crate. This is by design, and it is a prerequisite task.

`.claude/CLAUDE.md` (M1) declares four crate classes: Sim, Determinism-relevant,
**Boundary** (`bridge`), and **Presentation** (`mesh`, `ui`, `client`).

The lint today has three `Policy` variants: `Fixed`, `StrictF64`, `DeterminismRelevant`.
**Neither `Boundary` nor `Presentation` exists.** Consequences, all fail-closed:

- Any crate not in `POLICY_OVERRIDES` defaults to `Policy::Fixed` — the **full float ban**.
  `polytope-client` would report a finding on every float in a renderer.
- `NOT_LINTED` is `["xtask", "polytope-benches"]`. Every new M1 crate is linted.
- `PRESENTATION_CRATES` contains `"bevy"`, and the layering rule flags any sim crate
  depending on a presentation crate. With no Presentation policy, `polytope-client` *is* a
  sim crate, so depending on Bevy is a layering finding **and** a float finding.
- `DECLARED_INTERNAL_EDGES` lists 7 members and treats any undeclared edge as a finding
  **in both directions**. M1 adds roughly 8 crates; every edge among them is a finding
  until declared.

**Recommendation:** extend the lint *before* adding a crate — add `Policy::Presentation`
(no rules) and `Policy::Boundary`, extend `DECLARED_INTERNAL_EDGES` and
`ALLOWED_EXTERNAL_DEPS`, and keep the rule that a sim crate reaching a presentation crate
is a finding. That rule is the mechanical enforcement of M1's central discipline, so it
should get *stronger*, not be relaxed to make the build pass. Doing this as a deliberate
first task is cheap; doing it under pressure with a red lint is how a blanket allow gets
added.

Rayon in meshing is fine under a Presentation policy. Rayon anywhere reachable from a sim
crate is caught today by `no-unordered-reduction` plus the dependency-edge check, and
should stay caught.

### 7.2 227 code references point at the wrong documents

`crates/` and `xtask/` contain **227** references to `SPEC.md` (107), `PLAN.md` (76),
`VERIFICATION.md` (40) and `CLAUDE.md` (18). They were written against the M0 documents
and now resolve to the M1 ones at `.claude/`.

This is not cosmetic. M0 `SPEC.md` §4.3 is "Transcendentals"; M1 `SPEC.md` §4 is
"Vocabulary". A reader following `polytope-fixed`'s "see SPEC.md section 4.3" lands
somewhere unrelated and silently wrong. Section numbers do not line up anywhere.

**Recommendation:** rewrite the references in the sim crates to `claude.m0/SPEC.md` and
friends — mechanical, one pass, and it makes every reference correct permanently. Also
commit `claude.m0/` (it is currently untracked; the archive exists only in the working
tree and in git history under the old `.claude/` paths).

### 7.3 What M1 inherits and must not break

- **The two M0 gates stay live.** The fixed-point and strict-`f64` testsim digests are
  committed constants. M1 must not change `polytope-testsim`, `polytope-fixed`,
  `polytope-rng` or `polytope-sim-core` numerics without re-running the gate.
- **`SPAWN_WINDOW = 20_000` is pinned** by a const assertion because lowering it below the
  10,000-tick acceptance run moves the committed digests, and raising it lengthens every
  long run.
- **Both deferrals must close before M0 exit**, and §2.1 says nothing may still be open.
  M1 starting does not discharge them.
- **The nightly workflow exists but has never run.** Its 90-minute timeout is sized against
  a measured 11-minute long run, with headroom for slower hosted runners.

### 7.4 Sharp edges

- `crossplat-verify` compares whole ticks as of `aab249a`. Artifacts are ~21 MB per
  variant per platform, so a push uploads ~126 MB at 7-day retention. Fine, but a number
  someone should agree to rather than discover.
- The `fuzz` long run holds the recording and both hash streams in memory. One million
  ticks is comfortable; ten million has not been tried.
- On Windows, a running `polytope-testsim` binary blocks `cargo test --release` from
  relinking. Not a defect, but it looks like a build failure.

---

## 8. Recommendation

**Do not sign off yet.** The engineering is complete and the evidence for it is good; the
milestone is not, and the reason is almost entirely that this repository has never had a
remote.

The shortest path to a signable M0:

1. Push to a remote. Run CI once. Fix first-run workflow friction.
2. Confirm six artifacts upload and `crossplat-verify` goes green across the real matrix,
   including macOS — the one platform with no evidence at all today.
3. Enable branch protection with the checks named in `claude.m0/CLAUDE.md`.
4. Close D1 once G2 is green on three platforms; wire D2's baseline job.
5. Let the nightlies run 14 days and accumulate 10 merges.
6. Collect the three §3 signatures, the third from someone who reproduced the gate from a
   clean checkout using only the README.

Steps 1–3 are days. Steps 5–6 are weeks, and no amount of engineering compresses them.
