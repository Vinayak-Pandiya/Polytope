//! PLAN.md H1: every M1 `SPEC.md` section 15 budget in one table.
//!
//! `cargo run --locked --release -p polytope-benches --bin budgets`
//!
//! Prints markdown. A missed budget is shown, never an error: the exit code only
//! says whether the measurements ran. What needs a GPU or code that has not
//! landed is listed by name with the reason, not estimated.
//!
//! The world is the one the client starts in: seed 42, chunk 0, the default
//! spawn.

use polytope_bridge::present::{LodRegion, RenderSection, RenderWorld};
use polytope_bridge::{Bridge, BridgeConfig, Clock, TickOutput, worldgen_source};
use polytope_sim_core::{
    Actor, EntityId, InputCommand, MaterialId, Player, Schedule, System, VoxelCoord, World,
    advance_tick, apply_edits, encode_commands, step_players,
};
use polytope_voxel::{
    LocalPos, Representation, Section, SectionIndex, Voxel, VoxelBranch, section_leaf_hash,
};
use polytope_worldgen::Generator;
use polytope_worldgen::layout::initial_chunk;
use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SEED: u64 = 42;
const SPAWN: VoxelCoord = VoxelCoord {
    x: 512,
    y: 150,
    z: 600,
};
/// The section rows the client requests (`Y_BAND` in its `world.rs`).
const Y_BAND: std::ops::RangeInclusive<u8> = 11..=21;
const COLD_STARTS: usize = 5;
const EDITS: usize = 150;
const MIB: f64 = 1024.0 * 1024.0;

/// How a row's numbers relate to its budget.
#[derive(Clone, Copy, PartialEq)]
enum Covers {
    /// The numbers are the budgeted quantity.
    All,
    /// A lower bound: over the limit is a miss, under it proves nothing.
    Part,
}

fn verdict(covers: Covers, limit: f64, median: f64, p90: f64) -> &'static str {
    match covers {
        _ if median >= limit => "**NOT MET**",
        Covers::Part => "part only",
        Covers::All if p90 >= limit => "met at the median, p90 over",
        Covers::All => "met",
    }
}

/// The value `q` percent of the way through sorted `v`.
fn quantile(v: &[f64], q: usize) -> f64 {
    v[(v.len() - 1) * q / 100]
}

fn row(name: &str, limit: f64, unit: &str, covers: Covers, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    let [median, p90, max] = [50, 90, 100].map(|q| quantile(&v, q));
    println!(
        "| {name} | < {limit} {unit} | {median:.3} | {p90:.3} | {max:.3} | {} | {} |",
        v.len(),
        verdict(covers, limit, median, p90)
    );
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// The trimmed output of a shell command, `sh` or PowerShell by platform.
fn shell(unix: &str, windows: &str) -> String {
    let (exe, args) = if cfg!(windows) {
        ("powershell", ["-NoProfile", "-Command", windows])
    } else {
        ("sh", ["-e", "-c", unix])
    };
    let out = Command::new(exe).args(args).output().expect(exe);
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Resident memory of this process, MiB.
fn resident_mib() -> f64 {
    let pid = std::process::id();
    let text = shell(
        &if cfg!(target_os = "linux") {
            format!("awk '/^VmRSS/ {{ print $2 * 1024 }}' /proc/{pid}/status")
        } else {
            format!("ps -o rss= -p {pid} | awk '{{ print $1 * 1024 }}'")
        },
        &format!("(Get-Process -Id {pid}).WorkingSet64"),
    );
    // awk may print a large product as 1.2e+09; f64 reads both.
    text.parse::<f64>()
        .unwrap_or_else(|_| panic!("resident memory: {text:?}"))
        / MIB
}

fn machine() -> String {
    let cpu_and_ram = shell(
        if cfg!(target_os = "linux") {
            "grep -m1 'model name' /proc/cpuinfo | cut -d: -f2; grep MemTotal /proc/meminfo"
        } else {
            "sysctl -n machdep.cpu.brand_string hw.memsize"
        },
        "(Get-CimInstance Win32_Processor).Name; (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory",
    );
    format!(
        "{} {}, {} threads, {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, usize::from),
        cpu_and_ram.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

struct RealClock(Instant);

impl Clock for RealClock {
    fn now_nanos(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap()
    }
    fn sleep_until(&self, deadline: u64) {
        let wait = deadline.saturating_sub(self.now_nanos());
        std::thread::sleep(Duration::from_nanos(wait.min(20_000_000)));
    }
}

/// A mesh as the bridge returns it: positions, normals, materials, indices. Spelled
/// out because the lint declares no edge from here to `polytope-mesh`.
type HeldMesh = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u16>, Vec<u32>);

/// The client without its window: the bridge, and the decoded and meshed copies
/// the client would hold.
struct Headless {
    bridge: Bridge,
    player: EntityId,
    copies: RenderWorld,
    meshes: BTreeMap<SectionIndex, HeldMesh>,
}

impl Headless {
    fn start() -> Headless {
        let bridge = Bridge::start(BridgeConfig {
            seed: SEED,
            source: worldgen_source(SEED, 0).unwrap(),
            actors: vec![SPAWN],
            clock: Arc::new(RealClock(Instant::now())),
        });
        let player = bridge.actors()[0];
        Headless {
            bridge,
            player,
            copies: RenderWorld::default(),
            meshes: BTreeMap::new(),
        }
    }

    /// Rebuilds and holds the mesh of a loaded section.
    fn mesh(&mut self, i: SectionIndex) {
        let min = [i.x(), i.y(), i.z()].map(i64::from);
        let m = self
            .copies
            .mesh(&LodRegion { level: 0, min }, [[0.0; 3]; 2]);
        self.meshes
            .insert(i, (m.positions, m.normals, m.materials, m.indices));
    }

    /// The next tick's output. Panics if the sim died or stalled.
    fn next_output(&self) -> TickOutput {
        let start = Instant::now();
        loop {
            if let Some(o) = self.bridge.try_recv_output() {
                return o;
            }
            self.bridge.health().expect("the sim thread died");
            assert!(start.elapsed() < Duration::from_secs(300), "no tick");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Loads and meshes the surface band `radius` sections around the spawn (what
    /// the client's `--radius` streams), and returns the last output seen.
    fn load(&mut self, radius: i32) -> TickOutput {
        let near = |c: i32| {
            let c = c / 32;
            (c - radius).max(0) as u8..=(c + radius).min(31) as u8
        };
        let mut want = BTreeSet::new();
        for x in near(SPAWN.x) {
            for z in near(SPAWN.z) {
                want.extend(Y_BAND.map(|y| SectionIndex::new(x, y, z).unwrap()));
            }
        }
        let missing: Vec<_> = want
            .iter()
            .copied()
            .filter(|&i| !self.copies.contains(i))
            .collect();
        self.bridge.request_sections(missing);
        let mut last = self.next_output();
        loop {
            for (i, bytes) in &last.dirty_sections {
                self.copies
                    .insert(*i, RenderSection::decode(bytes).unwrap());
            }
            if want.iter().all(|&i| self.copies.contains(i)) {
                break;
            }
            last = self.next_output();
        }
        for &i in &want {
            self.mesh(i);
        }
        last
    }
}

/// Seconds from the start to the 3 x 3 columns around the spawn decoded and
/// meshed, and to standing on the ground there. The second is at least the fall
/// from the spawn point, a fixed number of ticks: only the first shows the work.
fn cold_start() -> (Headless, [f64; 2]) {
    let start = Instant::now();
    let mut h = Headless::start();
    let mut last = h.load(1);
    let loaded = start.elapsed().as_secs_f64();
    while !last.entities.iter().any(|e| e.on_ground) {
        last = h.next_output();
    }
    let walkable = start.elapsed().as_secs_f64();
    (h, [loaded, walkable])
}

/// The `i`-th edit position around `at`: within reach, spread over sections and
/// their borders, never in the column the player stands in or next to it.
fn edit_near(at: VoxelCoord, i: usize) -> VoxelCoord {
    let spread = |k: usize| {
        let d = (i * k % 26) as i32 - 13;
        if d >= 0 { d + 2 } else { d - 1 }
    };
    VoxelCoord::new(
        at.x + spread(5),
        at.y + (i % 7) as i32 - 3,
        at.z + spread(11),
    )
}

fn set_voxel(actor: EntityId, at: VoxelCoord, i: usize) -> InputCommand {
    InputCommand::SetVoxel {
        actor,
        at,
        material: MaterialId(1 + (i % 5) as u16),
        density: 200,
    }
}

/// Per edit: milliseconds from sending it to holding its tick's output, and to
/// decode the changed section and rebuild every mesh the tick names.
fn edits(h: &mut Headless, mut last: TickOutput) -> (Vec<f64>, Vec<f64>) {
    let (mut arrive, mut remesh) = (Vec::new(), Vec::new());
    for i in 0..EDITS {
        let command = set_voxel(h.player, edit_near(last.entities[0].at, i), i);
        let start = Instant::now();
        h.bridge.send_input(vec![command]);
        last = h.next_output();
        while last.inputs.is_empty() {
            last = h.next_output();
        }
        assert!(last.rejections.is_empty(), "{:?}", last.rejections);
        arrive.push(ms(start.elapsed()));
        let start = Instant::now();
        for (index, bytes) in &last.dirty_sections {
            h.copies
                .insert(*index, RenderSection::decode(bytes).unwrap());
        }
        for &index in &last.remesh {
            if h.copies.contains(index) {
                h.mesh(index);
            }
        }
        remesh.push(ms(start.elapsed()));
    }
    (arrive, remesh)
}

/// Non-uniform sections of a column sample, each from a cold generator, so its
/// column's cost is included; the sections themselves for the rehash rows.
fn worldgen() -> (Vec<f64>, Vec<Section>) {
    let d = initial_chunk(SEED, 0).unwrap();
    let warm = Generator::new(&d);
    let (mut times, mut sections) = (Vec::new(), Vec::new());
    for c in 0..64u8 {
        for y in 0..32 {
            let i = SectionIndex::new(c * 7 % 32, y, (c * 13 + 5) % 32).unwrap();
            if warm.generate(i).representation() == Representation::Uniform {
                continue;
            }
            let g = Generator::new(&d);
            let start = Instant::now();
            let s = black_box(g.generate(i));
            times.push(ms(start.elapsed()));
            sections.push(s);
        }
    }
    (times, sections)
}

/// One voxel write and the branch root after it, on `section`.
fn rehash(section: Section) -> Vec<f64> {
    let index = SectionIndex::new(16, 16, 18).unwrap();
    let mut branch = VoxelBranch::new();
    branch.insert(index, section);
    branch.root(|_| [7; 32]);
    (0..1000usize)
        .map(|i| {
            let at = LocalPos::from_index(i * 7919 % 32768).unwrap();
            let v = Voxel::new(MaterialId(1 + (i % 5) as u16), 129 + (i % 100) as u8).unwrap();
            let start = Instant::now();
            branch.section_mut(index, || unreachable!()).set(at, v);
            black_box(branch.root(|_| [7; 32]));
            ms(start.elapsed())
        })
        .collect()
}

/// Median milliseconds to re-encode `section` canonically after one write, and to
/// hash those bytes; and their length. The two parts of [`rehash`] that grow with
/// the section.
fn rehash_parts(mut section: Section) -> (f64, f64, usize) {
    let (mut encode, mut hash) = (Vec::new(), Vec::new());
    section.canonical();
    for i in 0..200usize {
        let v = Voxel::new(MaterialId(1 + (i % 5) as u16), 201).unwrap();
        section.set(LocalPos::from_index(i * 7919 % 32768).unwrap(), v);
        let start = Instant::now();
        black_box(section.canonical());
        encode.push(ms(start.elapsed()));
        let start = Instant::now();
        black_box(section_leaf_hash(section.canonical()));
        hash.push(ms(start.elapsed()));
    }
    encode.sort_by(f64::total_cmp);
    hash.sort_by(f64::total_cmp);
    let bytes = section.canonical().len();
    (quantile(&encode, 50), quantile(&hash, 50), bytes)
}

/// The bridge's schedule on the player's real world, off the clock: every tick
/// walks (turning each two seconds) and applies one edit near the player.
fn sim_ticks() -> Vec<f64> {
    static SYSTEMS: [System<Player>; 2] = [apply_edits::<Player>, step_players];
    const SCHEDULE: Schedule<Player> = Schedule::new(&SYSTEMS);
    let source = worldgen_source(SEED, 0).unwrap();
    let mut w: World<Player> = World::with_terrain(SEED, source());
    let actor = w.spawn(Player::at_voxel(SPAWN));
    while !w.get(actor).unwrap().on_ground {
        assert!(w.tick() < 1000, "never landed");
        advance_tick(&mut w, SCHEDULE, &encode_commands(&[]));
    }
    let mut walked = 0.0;
    let times = (0..600)
        .map(|i| {
            let p = *w.get(actor).unwrap();
            let mut commands = vec![set_voxel(actor, edit_near(p.voxel_position(), i), i)];
            if i % 60 == 0 {
                let dir = [[127, 0, 0], [0, 0, 127], [-127, 0, 0], [0, 0, -127]][i / 60 % 4];
                // Jumping, so the edits' own blocks do not end the walk.
                commands.push(InputCommand::Move {
                    actor,
                    dir,
                    jump: true,
                });
            }
            let input = encode_commands(&commands);
            let start = Instant::now();
            black_box(advance_tick(&mut w, SCHEDULE, &input));
            let took = ms(start.elapsed());
            assert!(w.rejections().is_empty(), "{:?}", w.rejections());
            let now = w.get(actor).unwrap().pos;
            walked += (now[0] - p.pos[0]).abs() + (now[2] - p.pos[2]).abs();
            took
        })
        .collect();
    assert!(walked > 20.0, "the player walked only {walked} m");
    times
}

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("error: budgets are measured in release: cargo run --release ...");
        std::process::exit(2);
    }
    use Covers::{All, Part};
    println!("## SPEC 15 budgets\n\nMachine: {}\n", machine());
    println!("| Budget | Limit | Median | p90 | Max | n | Met |");
    println!("|---|---|---|---|---|---|---|");

    // Memory first: later rows would leave freed pages in the process.
    let (mut h, first) = cold_start();
    h.load(8);
    let near = resident_mib();
    let last = h.load(32);
    let whole = resident_mib();
    let (sections, triangles) = (
        h.copies.len(),
        h.meshes.values().map(|m| m.3.len() / 3).sum::<usize>(),
    );
    let mesh = h
        .meshes
        .iter()
        .filter(|(_, m)| !m.3.is_empty())
        .map(|(&i, _)| {
            let start = Instant::now();
            black_box(h.copies.mesh(
                &LodRegion {
                    level: 0,
                    min: [i.x(), i.y(), i.z()].map(i64::from),
                },
                [[0.0; 3]; 2],
            ));
            ms(start.elapsed())
        })
        .collect();
    let (arrive, remesh) = edits(&mut h, last);
    drop(h);
    let mut cold = vec![first];
    cold.extend((1..COLD_STARTS).map(|_| cold_start().1));
    let (generate, sections_made) = worldgen();
    let dense_made = sections_made
        .iter()
        .filter(|s| s.representation() == Representation::Dense)
        .count();
    let mut dense = Section::uniform(Voxel::EMPTY);
    for i in 0..5000usize {
        let v = Voxel::new(MaterialId(1 + i as u16), 200).unwrap();
        dense.set(LocalPos::from_index(i * 6).unwrap(), v);
    }

    row(
        "Generate one surface section (cold column)",
        2.0,
        "ms",
        All,
        generate,
    );
    row(
        "Mesh one section, LOD 0, with borders",
        1.0,
        "ms",
        All,
        mesh,
    );
    row(
        "Edit to visible: decode and remesh, CPU (limit: one 60 fps frame)",
        16.667,
        "ms",
        Part,
        remesh,
    );
    row(
        "Sim tick, player walking + 1 edit",
        5.0,
        "ms",
        All,
        sim_ticks(),
    );
    row(
        "Rehash after a one-voxel edit, surface section",
        0.2,
        "ms",
        All,
        rehash(sections_made.last().unwrap().clone()),
    );
    let (encode, hash, bytes) = rehash_parts(dense.clone());
    row(
        "Rehash after a one-voxel edit, dense section (worst case)",
        0.2,
        "ms",
        All,
        rehash(dense),
    );
    row(
        "Memory, default view (radius 8), CPU, no renderer",
        1536.0,
        "MiB",
        Part,
        vec![near],
    );
    row(
        "Memory, whole chunk at LOD 0 (radius 32), CPU, no renderer",
        1536.0,
        "MiB",
        Part,
        vec![whole],
    );
    let [loaded, walkable] = [0, 1].map(|k| cold.iter().map(|c| c[k]).collect());
    row(
        "Cold start to terrain around the spawn meshed, no window",
        10.0,
        "s",
        Part,
        loaded,
    );
    row(
        "Cold start to walkable (includes the fall from the spawn), no window",
        10.0,
        "s",
        Part,
        walkable,
    );

    let mut arrive = arrive;
    arrive.sort_by(f64::total_cmp);
    println!(
        "\nEdit sent right after a tick to the next tick's output: median {:.1} ms, p90 {:.1} ms \
         (one tick is 33.3 ms). \
         Whole chunk: {sections} sections, {triangles} triangles.",
        quantile(&arrive, 50),
        quantile(&arrive, 90)
    );
    println!(
        "Dense rehash: encode {encode:.3} ms, leaf hash {hash:.3} ms, {bytes} bytes. \
         {dense_made} of {} generated sections are dense.",
        sections_made.len()
    );
    println!(
        "\n### Not measured here\n
| Budget | Why |
|---|---|
| Edit to visible remesh on the first frame after the tick | the client counts it (`EditLatency`, tested to be 1 without a renderer); what a screen shows needs a renderer |
| Memory with the LOD view, medium tier | GPU memory needs a real machine |
| 60 fps at 1 km view distance, medium tier | needs a GPU |
| Cold start to walkable with a window, medium tier | needs a GPU; the row above has no window, renderer or shader compilation |
| Cold start from a save | not landed yet: F5 (the client cannot load a save yet) |

Commands for a real machine: BENCHMARKS.md, \"M1 budgets\"."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_never_call_a_partial_row_met() {
        assert_eq!(verdict(Covers::All, 2.0, 1.0, 1.5), "met");
        assert_eq!(
            verdict(Covers::All, 2.0, 1.0, 2.5),
            "met at the median, p90 over"
        );
        assert_eq!(verdict(Covers::All, 2.0, 2.0, 2.5), "**NOT MET**");
        assert_eq!(verdict(Covers::Part, 2.0, 1.0, 1.0), "part only");
        assert_eq!(verdict(Covers::Part, 2.0, 3.0, 3.0), "**NOT MET**");
        assert_eq!(quantile(&[1.0, 2.0, 3.0], 50), 2.0);
        assert_eq!(quantile(&[1.0], 90), 1.0);
    }

    #[test]
    fn edits_stay_in_reach_and_off_the_player() {
        let p = VoxelCoord::new(512, 0, 600);
        for i in 0..1000 {
            let e = edit_near(p, i);
            let (dx, dz) = (e.x - p.x, e.z - p.z);
            assert!(polytope_sim_core::within_reach(p, e), "{e:?}");
            assert!(dx.abs() > 1 || dz.abs() > 1, "{e:?}");
        }
    }
}
