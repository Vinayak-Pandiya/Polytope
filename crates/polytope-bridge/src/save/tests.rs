//! F5 acceptance through the bridge, on real redb files: the root after a load is
//! the root at the save, and what follows is what an uninterrupted run does.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use polytope_sim_core::{EntityId, Hash, InputCommand, MaterialId, VoxelCoord, tick_to_nanos};
use polytope_voxel::SectionIndex;

use super::*;
use crate::tests::{FakeClock, floor, wait_for};
use crate::{Bridge, BridgeConfig, TickOutput};

const SEED: u64 = 7;
const SPAWN: VoxelCoord = VoxelCoord::new(10, 0, 10);

/// A save path in a directory of its own, removed at the end.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Temp {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pt-f5-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Temp(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("world.redb")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn request(path: PathBuf, mode: SaveMode, seed: Option<u64>) -> SaveRequest {
    SaveRequest {
        path,
        mode,
        seed,
        chunk: None,
        spawn: SPAWN,
    }
}

/// A bridge driven tick by tick: inputs sent before `tick` run in that tick.
struct Session {
    clock: Arc<FakeClock>,
    bridge: Bridge,
    ran: u64,
}

impl Session {
    fn open(request: &SaveRequest) -> Result<Session, String> {
        let clock = Arc::new(FakeClock::default());
        let bridge = Bridge::open_save_with(request, clock.clone(), |_, _| Some(floor()))?;
        Ok(Session {
            clock,
            bridge,
            ran: 0,
        })
    }

    fn load(path: PathBuf) -> Session {
        Session::open(&request(path, SaveMode::Load, None)).unwrap()
    }

    fn unsaved() -> Session {
        let clock = Arc::new(FakeClock::default());
        let bridge = Bridge::start(BridgeConfig {
            seed: SEED,
            source: floor(),
            actors: vec![SPAWN],
            clock: clock.clone(),
        });
        Session {
            clock,
            bridge,
            ran: 0,
        }
    }

    fn tick(&mut self) -> TickOutput {
        self.ran += 1;
        self.clock.set(tick_to_nanos(self.ran));
        let mut out = None;
        wait_for("a tick", || {
            out = self.bridge.try_recv_output();
            out.is_some()
        });
        out.unwrap()
    }

    /// Runs the script from the current tick up to `end`; the root of each tick.
    fn script_to(&mut self, end: u64) -> Vec<(u64, Hash)> {
        let mut roots = Vec::new();
        for t in self.bridge.first_tick() + self.ran..end {
            self.bridge.send_input(script(t, self.bridge.actors()[0]));
            let out = self.tick();
            assert_eq!(out.tick, t);
            roots.push((t, out.world_root));
        }
        roots
    }

    /// Asks for a save and waits for the answer.
    fn save(&self) -> SaveStatus {
        let before = self.bridge.save_status().answered;
        self.bridge.save_now();
        wait_for("the save", || self.bridge.save_status().answered > before);
        self.bridge.save_status()
    }
}

/// Walking, jumping, flying, and edits near the player, some of them rejected:
/// a pure function of the tick.
fn script(t: u64, actor: EntityId) -> Vec<InputCommand> {
    let x = 12 + (t * 7 % 9) as i32;
    let at = VoxelCoord::new(x, (t % 5) as i32, 14 + (t * 3 % 6) as i32);
    match t % 6 {
        0 => vec![InputCommand::Move {
            actor,
            dir: [[90, 0, 60], [-90, 0, -60]][(t / 6 % 2) as usize],
            jump: t.is_multiple_of(4),
        }],
        1 => vec![InputCommand::SetVoxel {
            actor,
            at,
            material: MaterialId(1 + (t % 4) as u16),
            density: 255,
        }],
        2 => vec![InputCommand::Mine {
            actor,
            at: VoxelCoord::new(x, -1, 14),
        }],
        4 if t.is_multiple_of(5) => vec![InputCommand::ToggleFly { actor }],
        _ => vec![],
    }
}

/// `PLAN.md` F5: save, quit, load, go on; every root is the uninterrupted run's.
#[test]
fn a_loaded_world_goes_on_exactly_like_one_that_never_stopped() {
    let want = Session::unsaved().script_to(120);
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    assert_eq!(s.bridge.first_tick(), 0);
    let mut got = s.script_to(50);
    s.bridge.quit().unwrap();
    assert_eq!(s.bridge.save_status().saved, Some(50));
    drop(s);

    // The seed comes from the save. This time the bridge is only dropped.
    let mut s = Session::load(temp.file());
    assert_eq!(s.bridge.first_tick(), 50);
    got.extend(s.script_to(77));
    drop(s);

    let mut s = Session::open(&request(temp.file(), SaveMode::LoadOrNew, Some(SEED))).unwrap();
    assert_eq!(s.bridge.first_tick(), 77);
    got.extend(s.script_to(120));
    assert_eq!(got, want);
}

/// The state itself, not only what follows from it: the saved world has the root
/// of a world that ran the same inputs, and the edited section reaches the client.
#[test]
fn the_root_after_a_load_is_the_root_at_the_save() {
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    let at = VoxelCoord::new(12, 0, 10);
    s.bridge.send_input(vec![InputCommand::SetVoxel {
        actor: s.bridge.actors()[0],
        at,
        material: MaterialId(3),
        density: 255,
    }]);
    s.tick();
    // Nothing moves and nothing is sent: tick after tick the state is the same but
    // for the tick number, and the root of a tick is taken before that changes.
    let idle = s.tick();
    let actors = s.bridge.actors().to_vec();
    s.bridge.quit().unwrap();

    let opened = open(&request(temp.file(), SaveMode::Load, None)).unwrap();
    let (_save, world) = load(opened);
    assert_eq!(world.tick(), 2);
    let mut again = Session::unsaved();
    again.bridge.send_input(vec![InputCommand::SetVoxel {
        actor: actors[0],
        at,
        material: MaterialId(3),
        density: 255,
    }]);
    again.tick();
    assert_eq!(again.tick().world_root, idle.world_root);
    let third = again.tick().world_root;
    drop(_save);

    let mut s = Session::load(temp.file());
    assert_eq!(s.bridge.actors(), actors);
    let section = at.locate().unwrap().0;
    s.bridge.request_sections(vec![section]);
    let out = s.tick();
    assert_eq!(out.world_root, third);
    assert_eq!(
        out.dirty_sections[0].0, section,
        "the edit is in the sim, so it answers at once"
    );
}

fn load(opened: Opened) -> (Save, World<Player>) {
    use polytope_sim_core::{Schedule, System, apply_edits, step_players};
    static SYSTEMS: [System<Player>; 2] = [apply_edits::<Player>, step_players];
    let seed = opened.seed;
    let setup = move || Setup {
        schedule: Schedule::new(&SYSTEMS),
        fresh: Box::new(move || World::with_terrain(seed, floor()())),
        initial: Box::new(|w: &mut World<Player>| {
            w.spawn(Player::at_voxel(SPAWN));
        }),
    };
    Save::load(opened, Box::new(setup), Status::default())
        .map_err(|e| panic!("{e}"))
        .unwrap()
}

/// `VERIFICATION.md` 1.6 "Save size": exploring is not editing.
#[test]
fn an_explored_unedited_save_holds_no_sections() {
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, None)).unwrap();
    let asked: Vec<SectionIndex> = (0..32)
        .map(|x| SectionIndex::new(x, 16, 3).unwrap())
        .collect();
    s.bridge.request_sections(asked.clone());
    let mut seen = 0;
    wait_for("the sections", || {
        seen += s.tick().dirty_sections.len();
        seen == asked.len()
    });
    s.bridge.quit().unwrap();
    let (_, world) = load(open(&request(temp.file(), SaveMode::Load, None)).unwrap());
    assert!(world.tick() > 0);
    assert_eq!(world.terrain().unwrap().materialized_indices(), []);
}

/// Inputs already sent when the player quits are in the save.
#[test]
fn quitting_keeps_the_inputs_already_sent() {
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, None)).unwrap();
    s.script_to(3);
    let actor = s.bridge.actors()[0];
    s.bridge.send_input(vec![InputCommand::SetVoxel {
        actor,
        at: VoxelCoord::new(12, 4, 10),
        material: MaterialId(2),
        density: 255,
    }]);
    s.bridge.quit().unwrap();
    let (_, world) = load(open(&request(temp.file(), SaveMode::Load, None)).unwrap());
    assert_eq!(world.tick(), 4);
    let (section, local) = VoxelCoord::new(12, 4, 10).locate().unwrap();
    let voxel = world.terrain().unwrap().voxel(section, local);
    assert_eq!(voxel.material(), MaterialId(2));
}

/// A save that fails is said, the sim goes on, and the next one that works holds
/// everything, including what was done while saving did not work.
#[test]
fn a_failed_save_is_reported_and_loses_nothing() {
    let want = Session::unsaved().script_to(100);
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    let mut got = s.script_to(40);
    assert_eq!(s.save().error, None);
    got.extend(s.script_to(45));

    let broken = temp.file().with_extension("broken");
    std::fs::write(&broken, b"").unwrap();
    let status = s.save();
    let why = status.error.expect("the save failed");
    assert!(why.contains("world.redb"), "{why}");
    assert_eq!(status.saved, Some(40), "the last good one");
    got.extend(s.script_to(70));
    assert_eq!(s.bridge.quit().unwrap_err(), why);
    got.extend(s.script_to(75));

    std::fs::remove_file(&broken).unwrap();
    let status = s.save();
    assert_eq!((status.saved, status.error), (Some(75), None));
    got.extend(s.script_to(80));
    s.bridge.quit().unwrap();
    drop(s);
    let mut s = Session::load(temp.file());
    assert_eq!(s.bridge.first_tick(), 80);
    got.extend(s.script_to(100));
    assert_eq!(got, want);
}

fn refusal(request: &SaveRequest) -> String {
    match Session::open(request) {
        Ok(_) => panic!("{request:?} was not refused"),
        Err(why) => {
            assert!(why.contains("world.redb"), "names the file: {why}");
            assert!(!why.contains('\n'), "one line: {why}");
            why
        }
    }
}

#[test]
fn what_cannot_be_loaded_is_refused_in_words_and_left_alone() {
    let temp = Temp::new();
    let at = |mode, seed| request(temp.file(), mode, seed);
    // Nothing there: loading must not create it.
    let why = refusal(&at(SaveMode::Load, None));
    assert!(why.contains("there is no save here"), "{why}");
    assert!(!temp.0.exists());
    let mut none = at(SaveMode::New, None);
    none.chunk = Some(999);
    let why = refusal(&none);
    assert!(why.contains("chunk 999 is outside"), "{why}");
    assert!(!temp.0.exists());

    let mut s = Session::open(&at(SaveMode::New, Some(SEED))).unwrap();
    s.script_to(20);
    s.bridge.quit().unwrap();
    drop(s);
    let good = std::fs::read(temp.file()).unwrap();
    let untouched = |bytes: &[u8]| assert!(std::fs::read(temp.file()).unwrap() == bytes);

    let why = refusal(&at(SaveMode::New, Some(SEED)));
    assert!(why.contains("already a file"), "{why}");
    let why = refusal(&at(SaveMode::LoadOrNew, Some(8)));
    assert!(why.contains("seed 7, not seed 8"), "{why}");
    let mut other = at(SaveMode::Load, None);
    other.chunk = Some(3);
    let why = refusal(&other);
    assert!(why.contains("chunk 0, not chunk 3"), "{why}");
    untouched(&good);

    // Damaged, or not a save.
    for bytes in [&good[..good.len() / 2], &good[..100], b"hello", b""] {
        std::fs::write(temp.file(), bytes).unwrap();
        for mode in [SaveMode::Load, SaveMode::LoadOrNew] {
            refusal(&at(mode, None));
            untouched(bytes);
        }
    }

    // The store says the same words for an old layout (its own test).
    std::fs::write(temp.file(), &good).unwrap();
    assert_eq!(Session::load(temp.file()).bridge.first_tick(), 20);
}

/// One damaged bit in the file, in the head or in the current snapshot, costs
/// nothing: the head's copy and the previous snapshot are used.
#[test]
fn a_damaged_bit_in_a_record_does_not_cost_the_save() {
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    s.script_to(20);
    s.bridge.quit().unwrap();
    drop(s);
    let good = std::fs::read(temp.file()).unwrap();
    // Every record of the chunk but the deltas holds the descriptor's hash.
    let hash = initial_chunk(SEED, 0).unwrap().hash();
    let found: Vec<usize> = (0..good.len() - 32)
        .filter(|&i| good[i..i + 32] == hash)
        .collect();
    assert!(found.len() >= 4, "two heads, two snapshots: {found:?}");
    for at in found {
        let mut bad = good.clone();
        bad[at + 5] ^= 4;
        std::fs::write(temp.file(), &bad).unwrap();
        let s = Session::open(&request(temp.file(), SaveMode::Load, None));
        let s = s.unwrap_or_else(|why| panic!("bit at {at}: {why}"));
        assert_eq!(s.bridge.first_tick(), 20, "bit at {at}");
    }
}

/// A save whose generated world is not the one this build makes.
#[test]
fn a_save_of_another_descriptor_is_refused() {
    let temp = Temp::new();
    let r = request(temp.file(), SaveMode::New, Some(SEED));
    let mut opened = open(&r).unwrap();
    opened.descriptor = initial_chunk(8, 0).unwrap();
    drop(load(opened));
    let before = std::fs::read(temp.file()).unwrap();
    let why = refusal(&request(temp.file(), SaveMode::Load, None));
    assert!(why.contains("different world generation"), "{why}");
    assert!(std::fs::read(temp.file()).unwrap() == before);
}

const CHILD: &str = "PT_F5_CHILD";
/// Ticks the script is compared over; the kills stop well before.
const SCRIPT_END: u64 = 4000;

/// Not a test by itself: the process [`killed_mid_checkpoint`] kills. It plays the
/// script on the save, asking for a checkpoint every third tick, for ever.
#[test]
fn crash_child() {
    let Ok(path) = std::env::var(CHILD) else {
        return;
    };
    let mut s = Session::load(path.into());
    // The harness has printed "test <name> ... " without a newline.
    println!("\nL {}", s.bridge.first_tick());
    loop {
        let t = s.bridge.first_tick() + s.ran;
        s.script_to(t + 3);
        println!("K {}", t + 3);
        let status = s.save();
        assert_eq!((status.saved, status.error), (Some(t + 3), None));
        println!("S {}", t + 3);
    }
}

fn child(path: &std::path::Path) -> (Child, impl Iterator<Item = (char, u64)> + use<>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "save::tests::crash_child", "--nocapture"])
        .env(CHILD, path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let marks = lines.map_while(Result::ok).filter_map(|l| {
        let (tag, tick) = l.split_once(' ')?;
        let tag = ["L", "K", "S"].contains(&tag).then(|| tag.chars().next())?;
        Some((tag?, tick.parse().ok()?))
    });
    (child, marks)
}

/// The D4 harness's way, through the bridge: the process dies at a random moment of
/// a checkpoint the bridge is writing, again and again on one file. Every load must
/// be at or past the last save that was confirmed, and go on as the uninterrupted
/// run does: never a third state.
#[test]
fn killed_mid_checkpoint() {
    let kills = if cfg!(debug_assertions) { 12 } else { 60 };
    let temp = Temp::new();
    let s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    drop(s);
    let mut reference = Session::unsaved();
    let mut want: Vec<(u64, Hash)> = Vec::new();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for kill in 0..kills {
        let (mut process, mut marks) = child(&temp.file());
        let (tag, first) = marks.next().expect("the child loads");
        assert_eq!(tag, 'L', "kill {kill}");
        if kill == 0 {
            // Another process has the save.
            let why = refusal(&request(temp.file(), SaveMode::Load, None));
            assert!(why.contains("already open"), "{why}");
        }
        // Into the `nth` checkpoint, a random moment.
        let mut confirmed = first;
        for _ in 0..=next() % 3 {
            for (tag, tick) in marks.by_ref() {
                match tag {
                    'S' => confirmed = tick,
                    _ => break,
                }
            }
        }
        for _ in 0..next() % (1 << (next() % 24)) {
            std::hint::spin_loop();
        }
        process.kill().unwrap();
        process.wait().unwrap();
        for (tag, tick) in marks {
            if tag == 'S' {
                confirmed = tick;
            }
        }

        // redb repairs a killed save in place; the `.bak` must be it as it was.
        let as_killed = std::fs::read(temp.file()).unwrap();
        let mut s = Session::load(temp.file());
        let kept = std::fs::read(temp.file().with_extension("redb.bak")).unwrap();
        assert!(
            kept == as_killed,
            "kill {kill}: the .bak is the file as it was"
        );
        let at = s.bridge.first_tick();
        assert!(at >= confirmed, "kill {kill}: at {at}, saved {confirmed}");
        assert!(at + 4 < SCRIPT_END);
        let got = s.script_to(at + 4);
        want.extend(reference.script_to(at + 4));
        assert_eq!(got, want[at as usize..][..4], "kill {kill}");
        // Dropped: saves four ticks further on.
    }
}

/// A verifier's find: this file (the save of 20 scripted ticks with three bits
/// flipped) loaded, and aborted the process at its first write.
#[test]
fn a_damaged_save_that_loads_can_be_written() {
    let temp = Temp::new();
    std::fs::create_dir_all(&temp.0).unwrap();
    let damaged: &[u8] = include_bytes!("fixtures/damaged-at-first-write.redb");
    std::fs::write(temp.file(), damaged).unwrap();
    let mut s = Session::load(temp.file());
    let at = s.bridge.first_tick();
    // Past a once-a-second flush, then a checkpoint.
    s.script_to(at + 45);
    assert_eq!(s.save().error, None);
    s.bridge.quit().unwrap();
    drop(s);
    let kept = temp.file().with_extension("redb.bak");
    assert!(
        std::fs::read(kept).unwrap() == damaged,
        "the file as it was"
    );
    assert_eq!(Session::load(temp.file()).bridge.first_tick(), at + 45);
}

/// Random flipped bits: the save is refused in one line, or loads a state of the
/// real run and can be written. Never a crash, never a third state.
#[test]
fn random_damage_never_crashes_or_lies() {
    let temp = Temp::new();
    let mut s = Session::open(&request(temp.file(), SaveMode::New, Some(SEED))).unwrap();
    s.script_to(20);
    s.bridge.quit().unwrap();
    drop(s);
    let good = std::fs::read(temp.file()).unwrap();
    let want = Session::unsaved().script_to(55);
    let mut rng = 0xDEAD_BEEF_1234_5678u64;
    let trials = if cfg!(debug_assertions) { 70 } else { 150 };
    for trial in 0..trials {
        let mut bad = good.clone();
        for _ in 0..(1 + trial % 4) {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let at = (rng % bad.len() as u64) as usize;
            bad[at] ^= 1 << ((rng >> 60) & 7);
        }
        std::fs::write(temp.file(), &bad).unwrap();
        match Session::open(&request(temp.file(), SaveMode::Load, None)) {
            Ok(mut s) => {
                let at = s.bridge.first_tick();
                assert!(at <= 20, "trial {trial}: tick {at}");
                let end = at as usize + 35;
                let got = s.script_to(end as u64);
                assert_eq!(got[..], want[at as usize..end], "trial {trial}");
                assert_eq!(s.save().error, None, "trial {trial}");
            }
            Err(why) => {
                assert!(
                    why.contains("world.redb") && !why.contains('\n'),
                    "trial {trial}: {why}"
                );
            }
        }
    }
}
