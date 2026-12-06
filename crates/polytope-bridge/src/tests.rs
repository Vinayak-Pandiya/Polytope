//! F1 acceptance, driven by a fake clock so tick boundaries are exact. The
//! real-clock tests live in `polytope-benches/tests/bridge_realtime.rs`
//! (the lint bans `Instant` in this crate).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use polytope_sim_core::{
    InputCommand, MaterialId, RejectReason, SectionSource, VoxelCoord, tick_to_nanos,
};
use polytope_voxel::{Section, SectionIndex, Voxel};

use crate::{Bridge, BridgeConfig, Clock, OUTPUT_CAPACITY, SourceFactory, TickOutput};

/// Solid below `y = 0` and open above, so the player stands still at its spawn.
#[derive(Debug)]
struct Floor;

fn floor_voxel(index: SectionIndex) -> Voxel {
    if index.y() < 16 {
        Voxel::new(MaterialId(1), 255).unwrap()
    } else {
        Voxel::EMPTY
    }
}

impl SectionSource for Floor {
    fn generate(&self, index: SectionIndex) -> Section {
        Section::uniform(floor_voxel(index))
    }

    fn default_leaf(&self, index: SectionIndex) -> polytope_sim_core::Hash {
        // Two values, hashed once per call of a 32768-section root: cheap
        // enough, and exactly the default's value.
        polytope_voxel::section_leaf_hash(Section::uniform(floor_voxel(index)).canonical())
    }
}

fn floor() -> SourceFactory {
    Arc::new(|| Box::new(Floor))
}

#[derive(Default)]
struct FakeClock(AtomicU64);

impl FakeClock {
    fn set(&self, nanos: u64) {
        self.0.store(nanos, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_nanos(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn sleep_until(&self, _deadline: u64) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

struct Rig {
    clock: Arc<FakeClock>,
    bridge: Bridge,
    ticks: u64,
    seen: u64,
}

impl Rig {
    fn new() -> Rig {
        Rig::with_source(floor())
    }

    fn with_source(source: SourceFactory) -> Rig {
        let clock = Arc::new(FakeClock::default());
        let bridge = Bridge::start(BridgeConfig {
            seed: 7,
            source,
            actors: vec![VoxelCoord::new(10, 0, 10)],
            clock: clock.clone(),
        });
        Rig {
            clock,
            bridge,
            ticks: 0,
            seen: 0,
        }
    }

    /// Advances the fake clock by `n` whole ticks and returns their outputs.
    fn run(&mut self, n: u64) -> Vec<TickOutput> {
        self.ticks += n;
        self.clock.set(tick_to_nanos(self.ticks));
        let want = usize::try_from(n).unwrap().min(OUTPUT_CAPACITY);
        let mut out = Vec::new();
        for _ in 0..20_000 {
            out.extend(self.bridge.drain_outputs());
            if out.len() >= want {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.seen += out.iter().map(|o| o.coalesced + 1).sum::<u64>();
        assert_eq!(self.seen, self.ticks, "ticks produced");
        out
    }
}

fn set(rig: &Rig, x: i32) -> InputCommand {
    InputCommand::SetVoxel {
        actor: rig.bridge.actors()[0],
        at: VoxelCoord::new(x, 0, 10),
        material: MaterialId(1),
        density: 255,
    }
}

#[test]
fn exactly_n_ticks_after_n_periods() {
    let mut rig = Rig::new();
    for k in 0..10 {
        let out = rig.run(1);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tick, k);
    }
    // Just short of the next boundary: nothing runs.
    rig.clock.set(tick_to_nanos(11) - 1);
    std::thread::sleep(Duration::from_millis(30));
    assert!(rig.bridge.drain_outputs().is_empty());
}

#[test]
fn catch_up_runs_every_tick_without_skipping() {
    // 100 ticks span many wakes of MAX_CATCH_UP (8) each.
    let mut rig = Rig::new();
    let out = rig.run(100);
    assert_eq!(out.len(), 100);
    for (i, o) in out.iter().enumerate() {
        assert_eq!(o.tick, i as u64);
        assert_eq!(o.coalesced, 0);
    }
}

#[test]
fn set_voxel_dirties_its_section_and_changes_the_root() {
    let mut rig = Rig::new();
    let before = rig.run(1).pop().unwrap();
    rig.bridge.send_input(vec![set(&rig, 11)]);
    let out = rig.run(1).pop().unwrap();
    assert!(out.rejections.is_empty());
    assert_ne!(out.world_root, before.world_root);
    let (index, bytes) = &out.dirty_sections[0];
    assert_eq!(out.dirty_sections.len(), 1);
    assert_eq!(*index, VoxelCoord::new(11, 0, 10).locate().unwrap().0);
    // The snapshot is the canonical form: a decodable section holding the edit.
    let section = Section::from_canonical(bytes).unwrap();
    let local = VoxelCoord::new(11, 0, 10).locate().unwrap().1;
    assert_eq!(section.get(local).material(), MaterialId(1));
    assert_eq!(out.entities.len(), 1);
}

#[test]
fn invalid_commands_come_back_as_rejections() {
    let mut rig = Rig::new();
    rig.bridge.send_input(vec![set(&rig, 11), set(&rig, 500)]);
    let out = rig.run(1).pop().unwrap();
    assert_eq!(out.rejections.len(), 1);
    assert_eq!(out.rejections[0].index, 1);
    assert_eq!(out.rejections[0].reason, RejectReason::OutOfReach);
    assert_eq!(out.dirty_sections.len(), 1, "only the accepted edit");
}

#[test]
fn requested_sections_arrive_in_the_next_output() {
    let mut rig = Rig::new();
    let index = VoxelCoord::new(40, 0, 40).locate().unwrap().0;
    rig.bridge.request_sections(vec![index]);
    // Unedited sections come from a worker: some tick soon delivers it, once.
    let got: Vec<_> = (0..200)
        .flat_map(|_| rig.run(1))
        .flat_map(|o| o.dirty_sections)
        .collect();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, index);
}

/// The same inputs at the same tick boundaries give the same root and
/// rejection sequences through the bridge.
#[test]
fn identical_inputs_identical_roots() {
    let script = |rig: &mut Rig| {
        let mut roots = Vec::new();
        for t in 0..20 {
            if t % 3 == 0 {
                let c = vec![set(rig, 11 + t), set(rig, 900)];
                rig.bridge.send_input(c);
            }
            for o in rig.run(1) {
                roots.push((o.world_root, o.rejections));
            }
        }
        roots
    };
    let (a, b) = (script(&mut Rig::new()), script(&mut Rig::new()));
    assert_eq!(a, b);
    assert!(a.iter().any(|(_, r)| !r.is_empty()));
}

/// A consumer that never reads: the queue stays at its cap, folds keep the
/// edit, and the sim reached every tick.
#[test]
fn stalled_consumer_is_bounded_and_loses_no_edits() {
    let rig = Rig::new();
    rig.bridge.send_input(vec![set(&rig, 11)]);
    let total = OUTPUT_CAPACITY as u64 * 3;
    rig.clock.set(tick_to_nanos(total));
    // Give the sim ample time to catch up without reading.
    std::thread::sleep(Duration::from_millis(500));
    let out = rig.bridge.drain_outputs();
    assert_eq!(out.len(), OUTPUT_CAPACITY);
    assert_eq!(out.last().unwrap().tick, total - 1);
    assert_eq!(out[0].dirty_sections.len(), 1, "edit survived folding");
    assert_eq!(
        out.iter().map(|o| o.coalesced + 1).sum::<u64>(),
        total,
        "every tick accounted for"
    );
}

fn section_of(x: i32, y: i32, z: i32) -> SectionIndex {
    VoxelCoord::new(x, y, z).locate().unwrap().0
}

fn set_at(rig: &Rig, at: VoxelCoord, material: u16) -> InputCommand {
    InputCommand::SetVoxel {
        actor: rig.bridge.actors()[0],
        at,
        material: MaterialId(material),
        density: 255,
    }
}

/// Two edits to one voxel in different ticks, consumer never reading: the
/// folded output carries the later bytes, not the oldest.
#[test]
fn folding_keeps_the_latest_section_bytes() {
    let rig = Rig::new();
    let at = VoxelCoord::new(11, 0, 10);
    rig.bridge.send_input(vec![set_at(&rig, at, 1)]);
    rig.clock.set(tick_to_nanos(1));
    std::thread::sleep(Duration::from_millis(200));
    rig.bridge.send_input(vec![set_at(&rig, at, 2)]);
    rig.clock.set(tick_to_nanos(OUTPUT_CAPACITY as u64 * 2));
    std::thread::sleep(Duration::from_millis(500));
    let out = rig.bridge.drain_outputs();
    assert!(out[0].coalesced > 0, "the edits were folded");
    let (_, bytes) = &out[0].dirty_sections[0];
    let section = Section::from_canonical(bytes).unwrap();
    assert_eq!(
        section.get(at.locate().unwrap().1).material(),
        MaterialId(2)
    );
    // The input log survives folding: both edits, in tick order.
    let ticks: Vec<u64> = out.iter().flat_map(|o| &o.inputs).map(|i| i.0).collect();
    assert_eq!(ticks.len(), 2);
    assert!(ticks[0] < ticks[1]);
}

/// A FillBox across a section face reports every section it touched.
#[test]
fn fill_box_reports_all_its_sections() {
    let mut rig = Rig::new();
    rig.bridge.send_input(vec![InputCommand::FillBox {
        actor: rig.bridge.actors()[0],
        min: VoxelCoord::new(30, 5, 10),
        max: VoxelCoord::new(34, 6, 11),
        material: MaterialId(1),
        density: 255,
    }]);
    let out = rig.run(1).pop().unwrap();
    assert!(out.rejections.is_empty());
    let a = section_of(30, 5, 10);
    let b = section_of(34, 5, 10);
    assert_ne!(a, b);
    let got: Vec<_> = out.dirty_sections.iter().map(|d| d.0).collect();
    assert_eq!(got, vec![a, b]);
    assert!(out.remesh.contains(&a) && out.remesh.contains(&b));
}

#[test]
fn remesh_adds_border_neighbours_only() {
    let mut rig = Rig::new();
    // Interior voxel: just its own section.
    rig.bridge
        .send_input(vec![set_at(&rig, VoxelCoord::new(11, 5, 10), 1)]);
    let out = rig.run(1).pop().unwrap();
    assert_eq!(out.remesh, vec![section_of(11, 5, 10)]);
    // Local x = 31, y = 0 (the section's bottom layer): an edge voxel, so the
    // +x, -y and +x-y neighbours read it; -x-y-z-style corners do not apply.
    rig.bridge
        .send_input(vec![set_at(&rig, VoxelCoord::new(31, 0, 10), 1)]);
    let out = rig.run(1).pop().unwrap();
    let mut want = vec![
        section_of(31, 0, 10),
        section_of(32, 0, 10),
        section_of(31, -1, 10),
        section_of(32, -1, 10),
    ];
    want.sort();
    assert_eq!(out.remesh, want);
    assert_eq!(out.dirty_sections.len(), 1, "neighbours are not resent");
}

#[test]
fn input_records_carry_the_exact_bytes() {
    let mut rig = Rig::new();
    let cmds = vec![set(&rig, 11), set(&rig, 900)];
    rig.bridge.send_input(cmds.clone());
    let first = rig.run(1).pop().unwrap();
    assert_eq!(
        first.inputs,
        vec![(
            0,
            polytope_sim_core::encode_commands(&cmds).bytes().to_vec()
        )]
    );
    assert!(rig.run(1).pop().unwrap().inputs.is_empty());
}

/// The fake clock is set right after `start` returns; the first tick must
/// still happen (the origin is read before the thread exists).
#[test]
fn clock_set_immediately_after_start_is_not_missed() {
    for _ in 0..20 {
        let mut rig = Rig::new();
        assert_eq!(rig.run(1)[0].tick, 0);
    }
}

#[derive(Debug)]
struct Boom;

impl SectionSource for Boom {
    fn generate(&self, _: SectionIndex) -> Section {
        panic!("boom from the source")
    }
}

#[test]
fn a_sim_thread_panic_is_reported() {
    let rig = Rig::with_source(Arc::new(|| Box::new(Boom)));
    rig.bridge.request_sections(vec![section_of(40, 0, 40)]);
    rig.clock.set(tick_to_nanos(1));
    for _ in 0..2000 {
        if rig.bridge.health().is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rig.bridge.health().unwrap_err().contains("boom"));
}

/// A source whose workers can be held up: `generate` blocks off the sim
/// thread while the gate is shut, so the test controls when a worker's copy
/// of a section lands relative to an edit of it.
#[derive(Debug)]
struct Gated(Arc<std::sync::atomic::AtomicBool>);

impl SectionSource for Gated {
    fn generate(&self, index: SectionIndex) -> Section {
        let on_sim = std::thread::current().name() == Some("polytope-sim");
        while !on_sim && !self.0.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Section::uniform(floor_voxel(index))
    }

    fn default_leaf(&self, index: SectionIndex) -> polytope_sim_core::Hash {
        polytope_voxel::section_leaf_hash(Section::uniform(floor_voxel(index)).canonical())
    }
}

/// F-1's hazard: a worker generates section S, S is edited before the copy is
/// delivered. The client must end with the edit, never the generated copy.
#[test]
fn a_late_worker_copy_never_overwrites_an_edit() {
    let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let g = gate.clone();
    let mut rig = Rig::with_source(Arc::new(move || Box::new(Gated(g.clone()))));
    let at = VoxelCoord::new(30, 0, 10);
    let index = at.locate().unwrap().0;
    rig.bridge.request_sections(vec![index]);
    rig.run(2); // forwarded to a worker, which is now stuck in `generate`
    rig.bridge.send_input(vec![set_at(&rig, at, 2)]);
    let mut seen = rig.run(1);
    gate.store(true, Ordering::SeqCst);
    for _ in 0..50 {
        seen.extend(rig.run(1));
        std::thread::sleep(Duration::from_millis(2));
    }
    let delivered: Vec<_> = seen
        .iter()
        .flat_map(|o| o.dirty_sections.iter().filter(|d| d.0 == index))
        .collect();
    assert_eq!(delivered.len(), 2, "the edit, then the worker's slot");
    for (_, bytes) in delivered {
        let section = Section::from_canonical(bytes).unwrap();
        assert_eq!(
            section.get(at.locate().unwrap().1).material(),
            MaterialId(2)
        );
    }
}

#[test]
fn movement_commands_move_the_player_and_are_logged() {
    let mut rig = Rig::new();
    let actor = rig.bridge.actors()[0];
    let start = rig.run(2).pop().unwrap().entities[0];
    assert!(start.on_ground);
    rig.bridge.send_input(vec![InputCommand::Move {
        actor,
        dir: [127, 0, 0],
        jump: false,
    }]);
    let out = rig.run(30);
    assert!(out.iter().all(|o| o.rejections.is_empty()));
    assert_eq!(out[0].inputs.len(), 1);
    let end = out.last().unwrap().entities[0];
    let moved = (i64::from(end.pos[0] - start.pos[0]) * 100) >> crate::POS_FRAC_BITS;
    assert!((480..=520).contains(&moved), "moved {moved} cm in 1 s");
    assert_eq!(end.at.x, 10 + 5);
}

/// The parallel first-root path gives the sequential root, bit for bit.
#[test]
fn first_root_matches_a_sequential_world() {
    use polytope_sim_core::{Player, System, World, advance_tick, apply_edits, step_players};

    #[derive(Debug)]
    struct Varied;
    impl SectionSource for Varied {
        fn generate(&self, index: SectionIndex) -> Section {
            let m = 1 + (index.bits() % 7);
            Section::uniform(Voxel::new(MaterialId(m), 255).unwrap())
        }
    }
    static SYSTEMS: [System<Player>; 2] = [apply_edits::<Player>, step_players];
    let mut world: World<Player> = World::with_terrain(7, Box::new(Varied));
    world.spawn(Player::at_voxel(VoxelCoord::new(10, 0, 10)));
    let sequential = advance_tick(
        &mut world,
        polytope_sim_core::Schedule::new(&SYSTEMS),
        &polytope_sim_core::TickInput::empty(),
    );
    let mut rig = Rig::with_source(Arc::new(|| Box::new(Varied)));
    assert_eq!(rig.run(1)[0].world_root, sequential);
}

/// Walking, jumping, flying and editing through the bridge, recorded as the
/// bridge reports it, replayed into a fresh world: the same root every tick
/// (which hashes the player's exact `f64` bits) and the same snapshots.
#[test]
fn movement_and_edits_replay_identically() {
    use polytope_sim_core::{
        Player, Recording, Schedule, System, TickInput, World, advance_tick, apply_edits,
        step_players,
    };
    static SYSTEMS: [System<Player>; 2] = [apply_edits::<Player>, step_players];

    let mut rig = Rig::new();
    let actor = rig.bridge.actors()[0];
    let mv = |dir: [i8; 3], jump| InputCommand::Move { actor, dir, jump };
    let mut recorded: Vec<TickOutput> = Vec::new();
    for t in 0..150u64 {
        let commands = match t {
            0 => vec![mv([127, 0, 0], false)],
            15 => vec![
                set_at(&rig, VoxelCoord::new(14, 0, 10), 3),
                set_at(&rig, VoxelCoord::new(900, 0, 10), 3),
            ],
            30 => vec![mv([90, 0, -90], true)],
            50 => vec![InputCommand::ToggleFly { actor }, mv([127, 127, 0], false)],
            70 => vec![set_at(&rig, VoxelCoord::new(20, 5, 10), 1)],
            90 => vec![mv([-127, -127, 60], false)],
            110 => vec![InputCommand::ToggleFly { actor }, mv([0, 0, 0], false)],
            _ => vec![],
        };
        rig.bridge.send_input(commands);
        recorded.extend(rig.run(1));
    }
    assert!(recorded.iter().any(|o| !o.rejections.is_empty()));
    let positions: Vec<_> = recorded.iter().map(|o| o.entities[0].pos).collect();
    assert_ne!(positions[0], positions[149], "the player moved");

    let mut inputs = vec![TickInput::empty(); 150];
    for (tick, bytes) in recorded.iter().flat_map(|o| &o.inputs) {
        inputs[*tick as usize] = TickInput::new(bytes.clone());
    }
    let recording = Recording::new(7, inputs);
    let mut world: World<Player> = World::with_terrain(7, Box::new(Floor));
    world.spawn(Player::at_voxel(VoxelCoord::new(10, 0, 10)));
    for out in &recorded {
        let input = recording.input(out.tick).unwrap();
        let root = advance_tick(&mut world, Schedule::new(&SYSTEMS), input);
        assert_eq!(root, out.world_root, "root at tick {}", out.tick);
        assert_eq!(world.rejections(), &out.rejections[..], "tick {}", out.tick);
        let (_, p) = world.iter().next().unwrap();
        assert_eq!(p.position_fixed(), out.entities[0].pos);
    }
}
