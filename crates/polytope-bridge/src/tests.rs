//! F1 acceptance, driven by a fake clock so tick boundaries are exact. The
//! real-clock tests live in `polytope-benches/tests/bridge_realtime.rs`
//! (the lint bans `Instant` in this crate).

use std::collections::BTreeSet;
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

pub(crate) fn floor() -> SourceFactory {
    Arc::new(|| Box::new(Floor))
}

#[derive(Default)]
pub(crate) struct FakeClock(AtomicU64);

impl FakeClock {
    pub(crate) fn set(&self, nanos: u64) {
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

/// Polls `cond` until it holds. A test never decides how long the sim thread
/// *should* take: under load it can be arbitrarily slow, and a fixed sleep
/// (or a fixed number of virtual ticks) races it. The bound is only a hang
/// guard (120 s at 1 ms a poll; longer where `sleep(1 ms)` rounds up).
pub(crate) fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..120_000 {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("timed out waiting for {what}");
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
        wait_for("tick outputs", || {
            out.extend(self.bridge.drain_outputs());
            out.len() >= want
        });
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
    // Unedited sections come from a worker, whose speed the test does not
    // control: tick until it lands, then confirm it lands once.
    let mut got = Vec::new();
    wait_for("the worker's section", || {
        got.extend(rig.run(1).into_iter().flat_map(|o| o.dirty_sections));
        !got.is_empty()
    });
    got.extend(rig.run(10).into_iter().flat_map(|o| o.dirty_sections));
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
    // The sim catches up without anyone reading.
    wait_for("the sim to reach the last tick", || {
        rig.bridge.latest_tick() == Some(total - 1)
    });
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
    wait_for("tick 0", || rig.bridge.latest_tick() == Some(0));
    rig.bridge.send_input(vec![set_at(&rig, at, 2)]);
    let last = OUTPUT_CAPACITY as u64 * 2;
    rig.clock.set(tick_to_nanos(last));
    wait_for("the last tick", || {
        rig.bridge.latest_tick() == Some(last - 1)
    });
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
    // The light path is its own: the edited section, not the mesher's border.
    assert_eq!(out.light_dirty, vec![section_of(31, 0, 10)]);
}

/// Requested sections are deliveries, not edits: neither path lists them, so
/// the client may spread their meshing over frames. A rejected edit dirties
/// nothing either.
#[test]
fn arrivals_and_rejections_dirty_neither_mesh_nor_light() {
    let mut rig = Rig::new();
    let index = section_of(40, 0, 40);
    rig.bridge.request_sections(vec![index]);
    rig.bridge.send_input(vec![set(&rig, 500)]);
    let mut got = Vec::new();
    wait_for("the worker's section", || {
        got.extend(rig.run(1));
        got.iter().any(|o| !o.dirty_sections.is_empty())
    });
    // An edited section asked for again comes from the sim itself.
    let at = VoxelCoord::new(11, 5, 10);
    rig.bridge.send_input(vec![set_at(&rig, at, 1)]);
    assert_eq!(rig.run(1)[0].remesh, vec![section_of(11, 5, 10)]);
    rig.bridge.request_sections(vec![section_of(11, 5, 10)]);
    let again = rig.run(1).pop().unwrap();
    assert_eq!(again.dirty_sections.len(), 1);
    got.push(again);
    assert_eq!(got[0].rejections.len(), 1);
    for o in &got {
        assert!(o.remesh.is_empty() && o.light_dirty.is_empty());
    }
}

/// Neither path loses an edit when a stalled consumer's outputs are folded.
#[test]
fn folding_keeps_mesh_and_light_dirt() {
    let rig = Rig::new();
    rig.bridge.send_input(vec![set(&rig, 11)]);
    rig.clock.set(tick_to_nanos(1));
    wait_for("tick 0", || rig.bridge.latest_tick() == Some(0));
    rig.bridge.send_input(vec![set(&rig, 32)]);
    let last = OUTPUT_CAPACITY as u64 * 2;
    rig.clock.set(tick_to_nanos(last));
    wait_for("the last tick", || {
        rig.bridge.latest_tick() == Some(last - 1)
    });
    let out = rig.bridge.drain_outputs();
    let (a, b) = (section_of(11, 0, 10), section_of(32, 0, 10));
    assert_eq!(out[0].light_dirty, vec![a, b]);
    assert!(out[0].remesh.contains(&a) && out[0].remesh.contains(&b));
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
    wait_for("the panic", || rig.bridge.health().is_err());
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
    // Both deliveries (the edit's, then the worker's slot) arrive in ticks the
    // test does not control the timing of; tick until they have, then a few
    // more to see there is no third.
    let count = |seen: &[TickOutput]| {
        seen.iter()
            .flat_map(|o| o.dirty_sections.iter().filter(|d| d.0 == index))
            .count()
    };
    wait_for("the worker's slot", || {
        seen.extend(rig.run(1));
        count(&seen) >= 2
    });
    seen.extend(rig.run(10));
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

// --- F4: edits through the bridge, as the client sends them -----------------
//
// These send integer commands straight to the bridge, the way the client does
// after targeting, with no client in the way: whatever the sim accepts or
// rejects here is the sim's own decision (`PLAN.md` F4: "test the rejection by
// bypassing the client filter"). The player stands at `(10, 0, 10)`: feet in
// voxel y = 0, eyes (1.6 m up) in voxel y = 1.

fn place_at(rig: &Rig, x: i32, y: i32, z: i32, material: u16) -> InputCommand {
    InputCommand::Place {
        actor: rig.bridge.actors()[0],
        at: VoxelCoord::new(x, y, z),
        material: MaterialId(material),
    }
}

fn mine_at(rig: &Rig, x: i32, y: i32, z: i32) -> InputCommand {
    InputCommand::Mine {
        actor: rig.bridge.actors()[0],
        at: VoxelCoord::new(x, y, z),
    }
}

fn voxel_in(out: &TickOutput, at: VoxelCoord) -> Voxel {
    let (index, local) = at.locate().unwrap();
    let (_, bytes) = out.dirty_sections.iter().find(|d| d.0 == index).unwrap();
    Section::from_canonical(bytes).unwrap().get(local)
}

#[test]
fn place_and_mine_round_trip_through_the_bridge() {
    let mut rig = Rig::new();
    let at = VoxelCoord::new(13, 0, 10);
    rig.bridge.send_input(vec![place_at(&rig, 13, 0, 10, 3)]);
    let placed = rig.run(1).pop().unwrap();
    assert!(placed.rejections.is_empty());
    assert_eq!(
        voxel_in(&placed, at),
        Voxel::new(MaterialId(3), 255).unwrap()
    );
    assert!(placed.remesh.contains(&at.locate().unwrap().0));
    rig.bridge.send_input(vec![mine_at(&rig, 13, 0, 10)]);
    let mined = rig.run(1).pop().unwrap();
    assert!(mined.rejections.is_empty());
    assert_eq!(voxel_in(&mined, at), Voxel::EMPTY);
    assert_ne!(placed.world_root, mined.world_root);
    // Mining air, placing into rock: rejected with their own reasons.
    rig.bridge.send_input(vec![
        mine_at(&rig, 13, 0, 10),
        place_at(&rig, 13, -1, 10, 3),
    ]);
    let out = rig.run(1).pop().unwrap();
    let reasons: Vec<_> = out.rejections.iter().map(|r| (r.index, r.reason)).collect();
    assert_eq!(
        reasons,
        vec![
            (0, RejectReason::NothingToMine),
            (1, RejectReason::Occupied)
        ]
    );
    assert!(out.dirty_sections.is_empty(), "rejections write nothing");
}

#[test]
fn the_sim_enforces_reach_from_the_eyes() {
    let mut rig = Rig::new();
    // Eyes are in voxel (10, 1, 10): x = 35 is exactly 25 away, 36 is not.
    // No client filter stands in the way here.
    rig.bridge.send_input(vec![
        place_at(&rig, 35, 1, 10, 1),
        place_at(&rig, 36, 1, 10, 1),
        place_at(&rig, 10, 1, 36, 1),
        place_at(&rig, 400, 1, 400, 1),
        // 25 above the eye voxel is fine; 26 is not.
        place_at(&rig, 10, 26, 10, 1),
        place_at(&rig, 10, 27, 10, 1),
    ]);
    let out = rig.run(1).pop().unwrap();
    let rejected: Vec<_> = out.rejections.iter().map(|r| (r.index, r.reason)).collect();
    assert_eq!(
        rejected,
        [1, 2, 3, 5].map(|i| (i, RejectReason::OutOfReach)).to_vec()
    );
    assert_eq!(out.dirty_sections.len(), 2, "35,1,10 and 10,26,10 landed");
}

#[test]
fn the_sim_refuses_edits_that_bury_the_player() {
    let mut rig = Rig::new();
    let actor = rig.bridge.actors()[0];
    let before = rig.run(1).pop().unwrap();
    rig.bridge.send_input(vec![
        place_at(&rig, 10, 0, 10, 1),
        place_at(&rig, 10, 1, 10, 1),
        InputCommand::FillBox {
            actor,
            min: VoxelCoord::new(8, 0, 8),
            max: VoxelCoord::new(12, 2, 12),
            material: MaterialId(1),
            density: 255,
        },
        // Just above the 1.8 m body, and beside it: fine.
        place_at(&rig, 10, 2, 10, 1),
        place_at(&rig, 11, 0, 10, 1),
    ]);
    let out = rig.run(1).pop().unwrap();
    let rejected: Vec<_> = out.rejections.iter().map(|r| (r.index, r.reason)).collect();
    assert_eq!(
        rejected,
        [0, 1, 2].map(|i| (i, RejectReason::WouldBury)).to_vec()
    );
    // The player did not move: nothing lifted or pushed them.
    assert_eq!(out.entities[0].pos, before.entities[0].pos);
    assert!(out.entities[0].on_ground);
}

/// A session of walking and editing, with every kind of rejection in it,
/// recorded as the bridge reports it and replayed into a fresh world: same
/// root, same rejections (reasons included), every tick.
#[test]
fn an_editing_session_replays_with_its_rejections() {
    use polytope_sim_core::{
        Player, Recording, Schedule, System, TickInput, World, advance_tick, apply_edits,
        step_players,
    };
    static SYSTEMS: [System<Player>; 2] = [apply_edits::<Player>, step_players];

    let mut rig = Rig::new();
    let actor = rig.bridge.actors()[0];
    let mut recorded: Vec<TickOutput> = Vec::new();
    for t in 0..120u64 {
        let commands = match t {
            2 => vec![place_at(&rig, 13, 0, 10, 4), place_at(&rig, 10, 0, 10, 4)],
            5 => vec![mine_at(&rig, 13, 0, 10), mine_at(&rig, 13, 0, 10)],
            8 => vec![InputCommand::Move {
                actor,
                dir: [127, 0, 0],
                jump: false,
            }],
            20 => vec![
                InputCommand::FillBox {
                    actor,
                    min: VoxelCoord::new(18, 0, 8),
                    max: VoxelCoord::new(20, 1, 12),
                    material: MaterialId(2),
                    density: 255,
                },
                place_at(&rig, 300, 0, 10, 1),
            ],
            // Walking east, the player meets the block from tick 20.
            60 => vec![mine_at(&rig, 18, 0, 10), place_at(&rig, 17, 0, 10, 5)],
            90 => vec![InputCommand::ToggleFly { actor }],
            _ => vec![],
        };
        rig.bridge.send_input(commands);
        recorded.extend(rig.run(1));
    }
    let reasons: BTreeSet<u8> = recorded
        .iter()
        .flat_map(|o| o.rejections.iter().map(|r| r.reason.code()))
        .collect();
    for want in [
        RejectReason::OutOfReach,
        RejectReason::NothingToMine,
        RejectReason::WouldBury,
    ] {
        assert!(reasons.contains(&want.code()), "{want:?} in {reasons:?}");
    }

    let mut inputs = vec![TickInput::empty(); 120];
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
    }
}
