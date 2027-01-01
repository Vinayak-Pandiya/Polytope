//! The nightly soak (`PLAN.md` H2, `VERIFICATION.md` 1.10): long sessions of
//! walking and editing, each saved, loaded, gone on with, loaded again and
//! replayed from its input log.
//!
//! An edit addresses one chunk (ROADMAP Q8), so "at least 25 chunks" is 25
//! *worlds* here, each one chunk of its own: world `n` of nightly seed `s` is
//! chunk `n % 16` of seed `s + n / 16`. Nothing crosses from one chunk to the
//! next; that needs Q8 answered.
//!
//! One session, everything in it a function of `(seed, chunk, tick)` and the
//! world it sees:
//!
//! * a player crosses the chunk back and forth, flying and walking in turns,
//!   and edits what is near, until the sim has *accepted* the number asked for;
//! * the session runs through the persister into redb, with checkpoints. Halfway
//!   the store is closed and the session goes on from the loaded world;
//! * the load at half-time and the one at the end must give the tick and root
//!   that were saved, from the current snapshot;
//! * the input log, read back from its file, replayed in a fresh world, must
//!   give the root of every tick, across the save and load.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::fmt;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use polytope_sim_core::{
    Actor, EntityId, InputCommand, MaterialId, Player, Purpose, SimRng, TickInput, VoxelCoord,
    World, advance_tick, encode_commands,
};
use polytope_worldgen::layout::initial_chunk;

use crate::WorldgenSections;
use crate::gate::{hex, leaves_of};
use crate::persister::{Persister, Setup, load_world_report};
use crate::replay::{Header, Log, PLAYER_SCHEDULE, Recorder};
use crate::save_gate::{Scratch, cached_world};

/// Chunks of an initial world.
const CHUNKS: u32 = 16;
/// Not a divisor of a session's length, so a load has a log to replay too.
const SNAPSHOT_EVERY: u64 = 500;
const SPAWN: VoxelCoord = VoxelCoord::new(40, 150, 512);
const SOAK: Purpose = Purpose::bulk(0x534F_414B);

/// The `(seed, chunk)` of world `n` of a night.
pub fn world_of(seed: u64, n: u32) -> (u64, u32) {
    (seed.wrapping_add(u64::from(n / CHUNKS)), n % CHUNKS)
}

/// What one session did.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Session {
    pub ticks: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub sections_edited: usize,
    /// Metres of `x` between the ends of the walk.
    pub crossed: i32,
}

impl fmt::Display for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ticks, {} edits accepted, {} rejected, {} sections edited, {} m crossed",
            self.ticks, self.accepted, self.rejected, self.sections_edited, self.crossed
        )
    }
}

struct Script {
    seed: u64,
    chunk: u32,
    /// Heading along `x`, and where the last look at the progress found us.
    east: bool,
    last: VoxelCoord,
}

impl Script {
    /// The commands of this tick, at most `most` edits among them.
    fn tick(&mut self, world: &World<Player>, id: EntityId, most: u64) -> Vec<InputCommand> {
        let tick = world.tick();
        let roll = |k: u64, n: u64| {
            let counter = u64::from(self.chunk) << 32 | k;
            (SimRng::roll(self.seed, tick, counter, SOAK) >> 8) % n
        };
        let within = |k: u64, r: u64| roll(k, 2 * r + 1) as i32 - r as i32;
        let (Some(player), Some(terrain)) = (world.get(id), world.terrain()) else {
            return Vec::new();
        };
        let at = player.voxel_position();
        let near = |x: i32, y: i32, z: i32| VoxelCoord::new(at.x + x, at.y + y, at.z + z);
        let mut out = Vec::new();
        if (tick / 256).is_multiple_of(2) != player.fly {
            out.push(InputCommand::ToggleFly { actor: id });
        }
        if tick.is_multiple_of(16) {
            let stuck = (at.x - self.last.x).abs() < 2;
            self.last = at;
            self.east = if self.east { at.x < 980 } else { at.x < 40 };
            let side = if self.east { 1 } else { -1 };
            let wobble = within(1, 60) as i8;
            out.push(InputCommand::Move {
                actor: id,
                dir: [
                    (127 * side) as i8,
                    if stuck { 127 } else { within(2, 40) as i8 },
                    wobble,
                ],
                jump: stuck,
            });
            if stuck && most > 0 {
                // Rock in the way: a passage through it.
                out.push(InputCommand::FillBox {
                    actor: id,
                    min: near(side, 0, -1),
                    max: near(8 * side, 4, 1),
                    material: MaterialId::EMPTY,
                    density: 0,
                });
                return out;
            }
        }
        for e in 0..(1 + roll(3, 5)).min(most) {
            let k = 16 * (e + 1);
            let target = near(within(k, 12), within(k + 1, 12), within(k + 2, 12));
            let material = MaterialId(1 + roll(k + 3, 5) as u16);
            let empty = target
                .locate()
                .is_none_or(|(s, l)| terrain.voxel(s, l).material() == MaterialId::EMPTY);
            out.push(match roll(k + 4, 16) {
                0..=7 => InputCommand::SetVoxel {
                    actor: id,
                    at: target,
                    material,
                    density: 1 + roll(k + 5, 255) as u8,
                },
                8..=12 if empty => InputCommand::Place {
                    actor: id,
                    at: target,
                    material,
                },
                8..=12 => InputCommand::Mine {
                    actor: id,
                    at: target,
                },
                13..=14 => {
                    let side = |k| roll(k, 4) as i32;
                    let air = roll(k + 9, 2) == 0;
                    InputCommand::FillBox {
                        actor: id,
                        min: target,
                        max: VoxelCoord::new(
                            target.x + side(k + 6),
                            target.y + side(k + 7),
                            target.z + side(k + 8),
                        ),
                        material: if air { MaterialId::EMPTY } else { material },
                        density: if air { 0 } else { 255 },
                    }
                }
                _ => InputCommand::Mine {
                    actor: id,
                    at: near(60, 0, 0),
                },
            });
        }
        out
    }
}

/// Runs the session of `(seed, chunk)` until `edits` edits were accepted, with
/// its stores in `work` and its input log written to `log`, which stays.
pub fn run(seed: u64, chunk: u32, edits: u64, work: &Path, log: &Path) -> Result<Session, String> {
    let descriptor = initial_chunk(seed, chunk).ok_or("no such chunk")?;
    let leaves = Arc::new(leaves_of(&WorldgenSections::new(&descriptor)));
    let setup = || {
        let (d, l) = (descriptor.clone(), leaves.clone());
        Setup {
            schedule: PLAYER_SCHEDULE,
            fresh: Box::new(move || cached_world(seed, &d, &l)),
            initial: Box::new(|w: &mut World<Player>| {
                w.spawn(Player::at_voxel(SPAWN));
            }),
        }
    };
    let key = u64::from(chunk);
    let scratch = Scratch::new(work, &format!("soak-{seed}-{chunk}"))?;
    let load = |tick: u64, root: Option<[u8; 32]>| -> Result<World<Player>, String> {
        let store = scratch.open()?;
        let (world, report) = load_world_report(&store, key, &descriptor, &setup(), Some(tick))
            .map_err(|e| format!("load at tick {tick}: {e:?}"))?;
        if report != Default::default() {
            return Err(format!("load at tick {tick} needed a fallback: {report:?}"));
        }
        if let Some(saved) = root
            && world.state_root() != saved
        {
            return Err(format!(
                "load at tick {tick}: root {}, saved {}",
                hex(&world.state_root()),
                hex(&saved)
            ));
        }
        Ok(world)
    };

    let header = Header {
        seed,
        chunk,
        players: vec![SPAWN],
    };
    let file = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let mut recorder = Recorder::new(file, &header)?;
    let mut script = Script {
        seed,
        chunk,
        east: true,
        last: SPAWN,
    };
    let mut done = Session::default();
    let mut roots = Vec::new();
    let mut saved = None;
    let (mut west, mut east) = (SPAWN.x, SPAWN.x);
    for goal in [edits / 2, edits] {
        let mut world = load(done.ticks, saved)?;
        let id = world.iter().next().ok_or("no player")?.0;
        let mut p = Persister::new(
            scratch.open()?,
            key,
            descriptor.clone(),
            setup(),
            SNAPSHOT_EVERY,
        );
        while done.accepted < goal {
            let tick = world.tick();
            if tick > 1000 + 4 * edits {
                return Err(format!("{tick} ticks and only {} edits", done.accepted));
            }
            let commands = script.tick(&world, id, goal - done.accepted);
            let input = encode_commands(&commands);
            roots.push(
                p.tick(&mut world, &input)
                    .map_err(|e| format!("save at tick {tick}: {e:?}"))?,
            );
            let applied: &[_] = match commands.is_empty() {
                true => &[],
                false => &[(tick, input.bytes().to_vec())],
            };
            recorder.record(tick, tick, applied)?;
            let moves = commands.iter().filter(|c| {
                matches!(
                    c,
                    InputCommand::Move { .. } | InputCommand::ToggleFly { .. }
                )
            });
            // The script's moves are always valid, so every rejection is an edit.
            let rejected = world.rejections().len() as u64;
            done.accepted += commands.len() as u64 - moves.count() as u64 - rejected;
            done.rejected += rejected;
            if let Some(p) = world.get(id) {
                let x = p.voxel_position().x;
                (west, east) = (west.min(x), east.max(x));
            }
        }
        p.flush().map_err(|e| format!("save: {e:?}"))?;
        done.ticks = world.tick();
        saved = Some(world.state_root());
        done.sections_edited = world
            .terrain()
            .map_or(0, |t| t.materialized_indices().len());
    }
    recorder.finish()?;
    done.crossed = east - west;
    load(done.ticks, saved)?;

    let log = Log::read(log)?;
    if log.ticks != done.ticks {
        return Err(format!(
            "the log holds {} of {} ticks",
            log.ticks, done.ticks
        ));
    }
    let Setup { fresh, initial, .. } = setup();
    let mut world = fresh();
    initial(&mut world);
    let empty = TickInput::empty();
    for (tick, live) in (0..).zip(&roots) {
        let input = log.inputs.get(&tick).unwrap_or(&empty);
        let root = advance_tick(&mut world, PLAYER_SCHEDULE, input);
        if root != *live {
            return Err(format!(
                "replay differs from the live session at tick {tick}: root {}, live {}",
                hex(&root),
                hex(live)
            ));
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_night_visits_distinct_chunks() {
        let night: BTreeSet<_> = (0..25).map(|n| world_of(42, n)).collect();
        assert_eq!(night.len(), 25);
        assert!(night.iter().all(|&(s, c)| initial_chunk(s, c).is_some()));
    }

    /// The nightly job in small: one world, few edits, the same path.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "seconds in release, minutes in debug")]
    fn a_short_soak_passes_and_repeats() {
        let dir = std::env::temp_dir().join(format!("polytope-soak-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let soak = |name: &str| {
            let log = dir.join(name);
            let done = run(42, 5, 300, &dir, &log).unwrap();
            (done, std::fs::read(log).unwrap())
        };
        let first = soak("a.log");
        assert_eq!(first, soak("b.log"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first.0.accepted, 300, "{}", first.0);
        assert!(first.0.rejected > 0 && first.0.crossed > 32, "{}", first.0);
    }
}
