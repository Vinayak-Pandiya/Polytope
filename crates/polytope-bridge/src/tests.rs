//! F1 acceptance, driven by a fake clock so tick boundaries are exact. The
//! real-clock tests live in `polytope-benches/tests/bridge_realtime.rs`
//! (the lint bans `Instant` in this crate).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use polytope_sim_core::{
    EmptySections, InputCommand, MaterialId, RejectReason, VoxelCoord, tick_to_nanos,
};
use polytope_voxel::Section;

use crate::{Bridge, BridgeConfig, Clock, OUTPUT_CAPACITY, TickOutput};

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
        let clock = Arc::new(FakeClock::default());
        let bridge = Bridge::start(BridgeConfig {
            seed: 7,
            source: Box::new(EmptySections::new()),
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
    let out = rig.run(1).pop().unwrap();
    assert_eq!(out.dirty_sections.len(), 1);
    assert_eq!(out.dirty_sections[0].0, index);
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
