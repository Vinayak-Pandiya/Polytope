//! The edit-replay gate's reference session (`PLAN.md` F6): a *scripted*
//! session, not one recorded from play. A script plays the client's part
//! against the real [`Bridge`]: it reads tick outputs, picks integer voxels from
//! its own copy of the world and sends [`InputCommand`]s. The clock is injected
//! and moves one tick at a time, so the session is the same on every run.
//!
//! The log it produces must be the committed `golden/edit_replay.log`, and the
//! roots the live sim reported must be the roots of the headless replay. To
//! regenerate the log, see `polytope-worldtool/README.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use polytope_bridge::{
    Bridge, BridgeConfig, Clock, EntityId, EntitySnapshot, Header, InputCommand, MaterialId,
    POS_FRAC_BITS, Recorder, RejectReason, SOLID_DENSITY, SectionIndex, SourceFactory, VoxelCoord,
    tick_to_nanos, worldgen_source,
};
use polytope_sim_core::{Purpose, SectionSource, SimRng, World};
use polytope_voxel::{Section, Voxel, section_leaf_hash};
use polytope_worldgen::density::{COPPER_ORE, IRON_ORE};
use polytope_worldtool::gate::hex;
use polytope_worldtool::replay::{Log, Trace};

const LOG: &[u8] = include_bytes!("../../polytope-worldtool/golden/edit_replay.log");
const STONE: MaterialId = MaterialId(1);
const DIRT: MaterialId = MaterialId(2);

#[derive(Default)]
struct FakeClock(AtomicU64);

impl Clock for FakeClock {
    fn now_nanos(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn sleep_until(&self, _deadline: u64) {
        std::thread::sleep(Duration::from_micros(100));
    }
}

/// The client's copy of the world: generated sections, replaced by the ones the
/// sim sends.
struct Copy {
    source: Box<dyn SectionSource>,
    sections: BTreeMap<SectionIndex, Section>,
}

impl Copy {
    fn voxel(&mut self, at: VoxelCoord) -> Voxel {
        let Some((index, local)) = at.locate() else {
            return Voxel::EMPTY;
        };
        let source = &self.source;
        self.sections
            .entry(index)
            .or_insert_with(|| source.generate(index))
            .get(local)
    }

    fn solid(&mut self, at: VoxelCoord) -> bool {
        self.voxel(at).density() >= SOLID_DENSITY
    }
}

struct Session<'a> {
    bridge: Bridge,
    clock: Arc<FakeClock>,
    copy: Copy,
    recorder: Recorder<&'a mut Vec<u8>>,
    actor: EntityId,
    player: EntitySnapshot,
    ticks: u64,
    roots: Vec<String>,
    rejected: Vec<RejectReason>,
}

fn add(a: VoxelCoord, x: i32, y: i32, z: i32) -> VoxelCoord {
    VoxelCoord::new(a.x + x, a.y + y, a.z + z)
}

impl<'a> Session<'a> {
    fn start(header: &Header, source: SourceFactory, log: &'a mut Vec<u8>) -> Self {
        let clock = Arc::new(FakeClock::default());
        let bridge = Bridge::start(BridgeConfig {
            seed: header.seed,
            source: source.clone(),
            actors: header.players.clone(),
            clock: clock.clone(),
        });
        let actor = bridge.actors()[0];
        Session {
            bridge,
            clock,
            copy: Copy {
                source: source(),
                sections: BTreeMap::new(),
            },
            recorder: Recorder::new(log, header).unwrap(),
            actor,
            player: EntitySnapshot {
                id: actor,
                at: header.players[0],
                pos: [0; 3],
                flying: false,
                on_ground: false,
            },
            ticks: 0,
            roots: Vec::new(),
            rejected: Vec::new(),
        }
    }

    /// Sends `commands` and runs the one tick that applies them.
    fn tick(&mut self, commands: &[InputCommand]) {
        self.bridge.send_input(commands.to_vec());
        self.ticks += 1;
        self.clock
            .0
            .store(tick_to_nanos(self.ticks), Ordering::SeqCst);
        let mut polls = 0;
        let out = loop {
            if let Some(out) = self.bridge.try_recv_output() {
                break out;
            }
            self.bridge.health().unwrap();
            polls += 1;
            assert!(polls < 3_000_000, "no output for tick {}", self.ticks - 1);
            std::thread::sleep(Duration::from_micros(100));
        };
        assert_eq!((out.tick, out.coalesced), (self.ticks - 1, 0));
        self.recorder
            .record(out.tick, out.tick, &out.inputs)
            .unwrap();
        for (index, bytes) in &out.dirty_sections {
            let section = Section::from_canonical(bytes).unwrap();
            self.copy.sections.insert(*index, section);
        }
        self.roots.push(hex(&out.world_root));
        self.rejected
            .extend(out.rejections.iter().map(|r| r.reason));
        self.player = out.entities[0];
    }

    fn at(&self) -> VoxelCoord {
        self.player.at
    }

    fn walk(&mut self, dir: [i8; 3], jump: bool, ticks: u64) {
        let actor = self.actor;
        self.tick(&[InputCommand::Move { actor, dir, jump }]);
        for _ in 1..ticks {
            self.tick(&[]);
        }
    }

    fn stop(&mut self) {
        self.walk([0; 3], false, 5);
    }

    fn toggle_fly(&mut self) {
        let actor = self.actor;
        self.tick(&[InputCommand::ToggleFly { actor }]);
    }

    fn land(&mut self) {
        for _ in 0..600 {
            if self.player.on_ground {
                return;
            }
            self.tick(&[]);
        }
        panic!("never landed: {:?}", self.player);
    }

    /// The top solid voxel of the column `(x, z)` at most 12 above or below
    /// the player's feet.
    fn ground(&mut self, dx: i32, dz: i32) -> VoxelCoord {
        let from = add(self.at(), dx, 12, dz);
        (0..24)
            .map(|d| add(from, 0, -d, 0))
            .find(|&at| self.copy.solid(at))
            .unwrap_or(add(from, 0, -24, 0))
    }

    fn set(&mut self, at: VoxelCoord, material: MaterialId, density: u8) -> InputCommand {
        InputCommand::SetVoxel {
            actor: self.actor,
            at,
            material,
            density,
        }
    }

    fn fill(&self, min: VoxelCoord, max: VoxelCoord, m: MaterialId, density: u8) -> InputCommand {
        InputCommand::FillBox {
            actor: self.actor,
            min,
            max,
            material: m,
            density,
        }
    }

    fn mine(&self, at: VoxelCoord) -> InputCommand {
        InputCommand::Mine {
            actor: self.actor,
            at,
        }
    }

    fn place(&self, at: VoxelCoord, material: MaterialId) -> InputCommand {
        InputCommand::Place {
            actor: self.actor,
            at,
            material,
        }
    }

    /// What the crosshair is on: the first solid voxel along `dir` within 40 m
    /// of the eyes (past the sim's reach, as in the client) and the voxel before
    /// it. Integers, so the script is the same everywhere.
    fn look(&mut self, dir: [i32; 3]) -> Option<(VoxelCoord, VoxelCoord)> {
        let mut eye = self.player.pos.map(i64::from);
        eye[1] += (8 << POS_FRAC_BITS) / 5;
        let longest = dir.iter().map(|d| d.abs()).max().filter(|&m| m > 0)?;
        let at = |k: i64| {
            let p = [0, 1, 2].map(|a| {
                let step = (i64::from(dir[a]) << POS_FRAC_BITS) / (4 * i64::from(longest));
                ((eye[a] + k * step) >> POS_FRAC_BITS) as i32
            });
            VoxelCoord::new(p[0], p[1], p[2])
        };
        let hit = (0..160).find(|&k| self.copy.solid(at(k)))?;
        (hit > 0).then(|| (at(hit), at(hit - 1)))
    }

    /// Flies to `goal`, carving a passage where there is rock.
    fn tunnel(&mut self, goal: VoxelCoord, near: i32) {
        for _ in 0..400 {
            let at = self.at();
            let d = [goal.x - at.x, goal.y - at.y, goal.z - at.z];
            let axis = (0..3).max_by_key(|&a| d[a].abs()).unwrap();
            if d[axis].abs() <= near {
                self.stop();
                return;
            }
            let mut to = [0; 3];
            to[axis] = 3 * d[axis].signum();
            let c = add(at, to[0], to[1], to[2]);
            let dir = to.map(|v| (v.signum() * 127) as i8);
            let carve = self.fill(add(c, -2, -1, -2), add(c, 2, 3, 2), MaterialId::EMPTY, 0);
            self.tick(&[carve]);
            self.walk(dir, false, 4);
        }
        panic!("never reached {goal:?} from {:?}", self.at());
    }

    /// The nearest ore voxel in the columns of sections around the player.
    fn nearest_ore(&mut self) -> VoxelCoord {
        let at = self.at();
        let mut best: Option<(i32, VoxelCoord)> = None;
        for dx in -2..=2 {
            for dz in -2..=2 {
                for dy in -5..=1 {
                    let c = add(at, 32 * dx, 32 * dy, 32 * dz);
                    let corner = VoxelCoord::new(c.x & !31, c.y & !31, c.z & !31);
                    for i in 0..32 * 32 * 32 {
                        let v = add(corner, i & 31, i >> 10, (i >> 5) & 31);
                        let (x, y, z) = (v.x - at.x, v.y - at.y, v.z - at.z);
                        let d2 = x * x + y * y + z * z;
                        if best.is_none_or(|b| d2 < b.0) && is_ore(self.copy.voxel(v).material()) {
                            best = Some((d2, v));
                        }
                    }
                }
            }
        }
        best.expect("ore near the player").1
    }
}

fn is_ore(m: MaterialId) -> bool {
    m == IRON_ORE || m == COPPER_ORE
}

/// The session: a little over two minutes of ticks.
fn play(s: &mut Session) {
    let actor = s.actor;
    // Falls to the ground, walks a loop over the hills, half of it jumping.
    s.land();
    for (i, dir) in [
        [127, 0, 0],
        [127, 0, 127],
        [0, 0, 127],
        [-90, 0, 90],
        [-127, 0, 0],
        [-40, 0, -127],
        [0, 0, -127],
        [90, 0, -90],
    ]
    .into_iter()
    .enumerate()
    {
        s.walk(dir, i % 2 == 1, 50);
    }
    s.stop();
    s.land();

    // Mines a trench, one voxel at a time, then what is under the feet.
    for dx in 2..7 {
        for dz in -1..=1 {
            let at = s.ground(dx, dz);
            s.tick(&[s.mine(at)]);
            s.tick(&[]);
        }
    }
    for _ in 0..3 {
        let below = add(s.at(), 0, -1, 0);
        s.tick(&[s.mine(below)]);
        s.land();
    }

    // Places a pillar, then edits its top to every kind of density.
    let base = s.ground(3, 3);
    for h in 1..=4 {
        s.tick(&[s.place(add(base, 0, h, 0), STONE)]);
        s.tick(&[]);
    }
    for (material, density) in [(DIRT, 255), (DIRT, 127), (STONE, 128), (STONE, 1)] {
        let set = s.set(add(base, 0, 4, 0), material, density);
        s.tick(&[set]);
    }

    // A stair of boxes, given corner by corner in both orders, and a walk up it.
    s.land();
    let foot = add(s.at(), 0, -1, 0);
    s.tick(&[
        s.fill(
            add(foot, 1, 1, -2),
            add(foot, 14, 9, 2),
            MaterialId::EMPTY,
            0,
        ),
        s.fill(add(foot, 14, 0, 2), add(foot, 1, 0, -2), STONE, 255),
    ]);
    for h in 1..=6 {
        s.tick(&[s.fill(add(foot, 14, h, 2), add(foot, 2 + h, h, -2), DIRT, 255)]);
    }
    s.walk([127, 0, 0], false, 90);
    s.stop();

    // Every reason a client's command can be rejected for. The out-of-reach
    // edits go straight to the bridge: no client could filter them.
    s.land();
    let here = s.at();
    let ghost = EntityId::from_bits(0xDEAD);
    let far = s.ground(24, 11);
    let invalid = s.set(add(here, 2, 1, 0), MaterialId::EMPTY, 200);
    let outside = s.set(VoxelCoord::new(-1, 0, 0), STONE, 255);
    let distant = s.set(add(here, 200, 0, 0), STONE, 255);
    let bury = s.set(here, STONE, 255);
    let rejected = [
        (
            InputCommand::ToggleFly { actor: ghost },
            RejectReason::UnknownActor,
        ),
        (
            InputCommand::Mine {
                actor: ghost,
                at: add(here, 0, -1, 0),
            },
            RejectReason::UnknownActor,
        ),
        (invalid, RejectReason::InvalidVoxel),
        (
            s.place(add(here, 2, 1, 0), MaterialId::EMPTY),
            RejectReason::InvalidVoxel,
        ),
        (outside, RejectReason::OutOfBounds),
        (
            s.fill(add(here, -8, 2, -8), add(here, 8, 17, 8), STONE, 255),
            RejectReason::VolumeTooLarge,
        ),
        (distant, RejectReason::OutOfReach),
        (s.mine(far), RejectReason::OutOfReach),
        (
            s.fill(add(here, 20, 0, 0), add(here, 27, 3, 3), STONE, 255),
            RejectReason::OutOfReach,
        ),
        (s.mine(add(here, 0, 3, 0)), RejectReason::NothingToMine),
        (s.place(add(here, 0, -1, 0), DIRT), RejectReason::Occupied),
        (s.place(add(here, 0, 1, 0), DIRT), RejectReason::WouldBury),
        (bury, RejectReason::WouldBury),
        (
            s.fill(add(here, -2, -1, -2), add(here, 2, 3, 2), DIRT, 255),
            RejectReason::WouldBury,
        ),
    ];
    for (command, reason) in rejected {
        let before = s.rejected.len();
        s.tick(&[command]);
        assert_eq!(s.rejected[before..], [reason], "{command:?}");
    }
    // Accepted and rejected ones in one tick: the index tells them apart.
    let before = s.rejected.len();
    s.tick(&[
        s.place(add(here, 0, 5, 0), STONE),
        s.place(add(here, 0, 5, 0), DIRT),
        s.mine(add(here, 0, 5, 0)),
        s.mine(add(here, 0, 5, 0)),
        InputCommand::Move {
            actor,
            dir: [-128, 0, 1],
            jump: true,
        },
    ]);
    assert_eq!(
        s.rejected[before..],
        [RejectReason::Occupied, RejectReason::NothingToMine]
    );
    s.walk([-127, 0, 0], true, 40);

    // Flies up and across, builds a floor in the air, lands on it, falls off.
    s.toggle_fly();
    s.walk([0, 127, 0], false, 45);
    s.walk([100, 20, -70], false, 60);
    s.stop();
    let c = s.at();
    s.tick(&[s.fill(add(c, -8, -4, -8), add(c, 7, -3, 7), STONE, 255)]);
    s.toggle_fly();
    s.land();
    s.walk([0, 0, 127], false, 90);
    s.stop();
    s.land();

    // Tunnels to the nearest deposit, mines it, puts ore back and mines that.
    s.toggle_fly();
    let up = add(s.at(), 0, 2, 0);
    let ore = s.nearest_ore();
    s.tunnel(ore, 3);
    let mut mined = Vec::new();
    for d in 0..13 * 13 * 13 {
        let at = add(s.at(), d % 13 - 6, d / 169 - 6, d / 13 % 13 - 6);
        let material = s.copy.voxel(at).material();
        if mined.len() < 60 && is_ore(material) {
            s.tick(&[s.mine(at)]);
            mined.push((at, material));
        }
    }
    assert!(mined.len() > 3, "a deposit to mine: {mined:?}");
    let (at, material) = mined[0];
    s.tick(&[s.place(at, material), s.mine(at)]);
    s.tunnel(VoxelCoord::new(s.at().x, up.y, s.at().z), 2);
    // Clear of the shaft, or the rest of the session is spent at its bottom.
    s.walk([0, 127, 0], false, 30);
    s.walk([-127, 0, 0], false, 45);
    s.stop();
    s.toggle_fly();
    s.land();

    // Plays about: a new heading now and then, a click on what is in view.
    for i in 0..2600u64 {
        let roll = |k: u64, n: u64| (SimRng::roll(42, i, k, Purpose::bulk(0xF6)) >> 8) % n;
        let mut commands = Vec::new();
        if roll(0, 20) == 0 {
            let axis = |k| (roll(k, 255) as i32 - 127) as i8;
            commands.push(InputCommand::Move {
                actor,
                dir: [axis(1), axis(2), axis(3)],
                jump: roll(4, 3) == 0,
            });
        }
        if roll(5, 250) == 0 {
            commands.push(InputCommand::ToggleFly { actor });
        }
        if roll(6, 4) == 0 {
            let axis = |k| roll(k, 201) as i32 - 100;
            let down = -(roll(8, 150) as i32) + 30;
            if let Some((hit, before)) = s.look([axis(7), down, axis(9)]) {
                commands.push(match roll(10, 8) {
                    0..=3 => s.mine(hit),
                    4..=5 => s.place(before, MaterialId(1 + roll(11, 5) as u16)),
                    6 => s.set(hit, DIRT, 1 + roll(12, 255) as u8),
                    _ => {
                        let side = |k| roll(k, 5) as i32;
                        let to = add(hit, side(13), side(14), side(15));
                        s.fill(
                            hit,
                            to,
                            MaterialId(roll(16, 3) as u16 * 2),
                            if roll(16, 3) == 0 { 0 } else { 255 },
                        )
                    }
                });
            }
        }
        s.tick(&commands);
    }
    s.stop();
}

/// Runs the session live; returns its log and the roots the sim reported.
fn session() -> (Vec<u8>, Vec<String>) {
    let header = Header {
        seed: 42,
        chunk: 0,
        players: vec![VoxelCoord::new(512, 150, 600)],
    };
    let mut log = Vec::new();
    let source = worldgen_source(header.seed, header.chunk).unwrap();
    let mut s = Session::start(&header, source, &mut log);
    play(&mut s);
    let seen: BTreeSet<u8> = s.rejected.iter().map(|r| r.code()).collect();
    // All but Malformed, UnsupportedVersion (the bridge encodes the input) and
    // NoTerrain (its world has terrain).
    assert_eq!(seen, (4..=11).collect::<BTreeSet<u8>>());
    let roots = std::mem::take(&mut s.roots);
    drop(s);
    (log, roots)
}

/// The committed log is what the script does against the bridge of this build,
/// and replaying it headless gives the roots the live sim reported.
#[test]
#[cfg_attr(debug_assertions, ignore = "~1 min in release, many in debug")]
fn scripted_session_is_the_committed_log_and_replays_to_the_live_roots() {
    let (log, roots) = session();
    let decoded = Log::decode(&log).unwrap();
    let trace = Trace::replay(&decoded, decoded.world().unwrap()).unwrap();
    assert!(trace.roots().eq(roots.iter()), "replay differs from live");
    if log != LOG {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("edit_replay.log");
        std::fs::write(&out, &log).unwrap();
        panic!(
            "the session is not the committed log ({} ticks, {} bytes); written to {}",
            decoded.ticks,
            log.len(),
            out.display()
        );
    }
}

/// Stone below `y = 0`, air above.
#[derive(Debug)]
struct Floor;

impl SectionSource for Floor {
    fn generate(&self, index: SectionIndex) -> Section {
        Section::uniform(if index.y() < 16 {
            Voxel::new(STONE, 255).unwrap()
        } else {
            Voxel::EMPTY
        })
    }

    fn default_leaf(&self, index: SectionIndex) -> polytope_sim_core::Hash {
        section_leaf_hash(self.generate(index).canonical())
    }
}

/// The same promise in a flat world, cheap enough for debug: what a bridge
/// output reports is enough to replay the session, rejections included.
#[test]
fn a_recorded_flat_session_replays_to_the_live_roots() {
    let header = Header {
        seed: 7,
        chunk: 0,
        players: vec![VoxelCoord::new(40, 3, 40)],
    };
    let mut log = Vec::new();
    let mut s = Session::start(&header, Arc::new(|| Box::new(Floor)), &mut log);
    s.land();
    s.walk([127, 0, 30], true, 20);
    let below = add(s.at(), 0, -1, 0);
    s.tick(&[s.mine(add(below, 2, 0, 0)), s.mine(add(below, 200, 0, 0))]);
    s.toggle_fly();
    s.walk([0, 127, 0], false, 5);
    let at = s.at();
    s.tick(&[s.fill(add(at, 1, 0, 1), add(at, 4, 3, 4), DIRT, 255)]);
    s.stop();
    assert_eq!(s.rejected, [RejectReason::OutOfReach]);
    let roots = std::mem::take(&mut s.roots);
    drop(s);
    let log = Log::decode(&log).unwrap();
    let world = World::with_terrain(7, Box::new(Floor));
    let trace = Trace::replay(&log, world).unwrap();
    assert!(trace.roots().eq(roots.iter()));
    let lines = trace.encode();
    assert!(lines.contains(" 1:8 1.15.1:"), "{lines}");
}
