//! The sim thread and its two channels (`SPEC.md` 11.2, `PLAN.md` F1).
//!
//! # What crosses
//!
//! In: [`Bridge::send_input`], integer-coordinate [`InputCommand`]s, queued and
//! applied at the next tick boundary in arrival order, encoded with the sim's
//! own wire format. Out: [`TickOutput`], one per tick.
//!
//! Sections leave as `Arc<[u8]>` of *canonical bytes*, not `Arc<Section>`: the
//! presentation side decodes its own copy (`Section::from_canonical`), so no
//! type that reaches sim storage is ever visible, and the bytes are exactly
//! what is hashed (invariant 10).
//!
//! # The clock
//!
//! The bridge reads no clock itself (the lint bans `Instant` here): the owner
//! injects a [`Clock`]. The client supplies a real one, tests a fake. Tick `k`
//! (0-based) runs once `now - start >= tick_to_nanos(k + 1)`, an absolute
//! deadline in exact integer nanoseconds, so there is no drift accumulation.
//! Behind schedule, the thread runs up to [`MAX_CATCH_UP`] ticks per wake, then
//! re-checks shutdown before continuing; tick numbers are never skipped.
//!
//! # The output queue
//!
//! A `Mutex<VecDeque>` of at most [`OUTPUT_CAPACITY`] outputs. The sim never
//! waits for the consumer: when full it folds the oldest output into the
//! next (dirty sections: latest bytes win; rejections concatenated, capped at
//! [`MAX_REJECTIONS`] with the overflow counted). Nothing is lost except
//! per-tick roots of ticks older than the window, and memory is bounded. The
//! lock is held for a push or a pop, never across a tick.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use polytope_sim_core::{
    Actor, CanonicalHash, EntityId, FieldSink, Hash, InputCommand, Rejection, Schedule,
    SectionSource, System, VoxelCoord, World, advance_tick, apply_edits, encode_commands,
    tick_to_nanos,
};
use polytope_voxel::SectionIndex;

/// Most ticks run per wake when behind schedule.
pub const MAX_CATCH_UP: u64 = 8;
/// Most per-tick outputs buffered before the oldest is folded into the next.
pub const OUTPUT_CAPACITY: usize = 256;
/// Most rejections kept in one (possibly folded) output.
pub const MAX_REJECTIONS: usize = 1024;

/// Monotonic time source, injected so the sim thread owns no wall clock.
pub trait Clock: Send + Sync + 'static {
    /// Nanoseconds from an arbitrary fixed origin; never decreases.
    fn now_nanos(&self) -> u64;
    /// Block until `now_nanos() >= deadline_nanos`. May return early (the
    /// caller re-checks), and should return within tens of milliseconds so
    /// shutdown stays prompt.
    fn sleep_until(&self, deadline_nanos: u64);
}

/// The stand-in actor component until F3's kinematic player: a voxel position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Avatar {
    pub at: VoxelCoord,
}

impl Actor for Avatar {
    fn voxel_position(&self) -> VoxelCoord {
        self.at
    }
}

impl CanonicalHash for Avatar {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.i32(self.at.x);
        sink.i32(self.at.y);
        sink.i32(self.at.z);
    }
}

/// A copy of one entity for rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntitySnapshot {
    pub id: EntityId,
    pub at: VoxelCoord,
}

/// Everything the presentation side learns about one tick.
#[derive(Clone, Debug)]
pub struct TickOutput {
    /// The tick just computed; `world_root` is the state at its end.
    pub tick: u64,
    pub world_root: Hash,
    /// Commands rejected this tick (plus folded ticks', see `coalesced`).
    pub rejections: Vec<Rejection>,
    /// Sections changed by accepted commands, or requested with
    /// [`Bridge::request_sections`]: canonical bytes, ascending index.
    pub dirty_sections: Vec<(SectionIndex, Arc<[u8]>)>,
    pub entities: Vec<EntitySnapshot>,
    /// Earlier ticks folded into this output because the consumer fell more
    /// than [`OUTPUT_CAPACITY`] ticks behind. Zero normally.
    pub coalesced: u64,
    /// Rejections discarded to stay within [`MAX_REJECTIONS`].
    pub rejections_dropped: u64,
}

/// What [`Bridge::start`] needs.
pub struct BridgeConfig {
    pub seed: u64,
    /// Generated sections: `worldgen(descriptor, section_index)`.
    pub source: Box<dyn SectionSource>,
    /// Actors to spawn, in order; see [`Bridge::actors`].
    pub actors: Vec<VoxelCoord>,
    pub clock: Arc<dyn Clock>,
}

enum Message {
    Input(Vec<InputCommand>),
    Sections(Vec<SectionIndex>),
}

type Queue = Mutex<VecDeque<TickOutput>>;

fn lock(queue: &Queue) -> MutexGuard<'_, VecDeque<TickOutput>> {
    queue.lock().unwrap_or_else(|e| e.into_inner())
}

/// The presentation side's whole view of the sim. Holds channel ends and a
/// join handle only: there is no path from here to the `World`.
///
/// ```compile_fail
/// # fn f(bridge: polytope_bridge::Bridge) { let _ = bridge.terrain_mut(); }
/// ```
/// ```compile_fail
/// # fn f(bridge: polytope_bridge::Bridge) { let _ = bridge.world(); }
/// ```
pub struct Bridge {
    inbox: Sender<Message>,
    outbox: Arc<Queue>,
    stop: Arc<AtomicBool>,
    actors: Vec<EntityId>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    /// Spawns the sim thread, which builds and owns the world. Returns once
    /// the actors exist (their ids are needed to address commands).
    pub fn start(config: BridgeConfig) -> Bridge {
        let (inbox, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let outbox: Arc<Queue> = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (outbox, stop) = (outbox.clone(), stop.clone());
            std::thread::Builder::new()
                .name("polytope-sim".into())
                .spawn(move || run(config, rx, ready_tx, &outbox, &stop))
                .expect("spawning the sim thread")
        };
        let actors = ready_rx.recv().expect("sim thread died during start");
        Bridge {
            inbox,
            outbox,
            stop,
            actors,
            thread: Some(thread),
        }
    }

    /// Entity ids of `BridgeConfig::actors`, in order.
    pub fn actors(&self) -> &[EntityId] {
        &self.actors
    }

    /// Queues commands for the next tick boundary, after earlier sends.
    pub fn send_input(&self, commands: Vec<InputCommand>) {
        if !commands.is_empty() {
            let _ = self.inbox.send(Message::Input(commands));
        }
    }

    /// Asks for the current canonical bytes of `sections` in the next tick's
    /// `dirty_sections` (initial load; chunk streaming).
    pub fn request_sections(&self, sections: Vec<SectionIndex>) {
        if !sections.is_empty() {
            let _ = self.inbox.send(Message::Sections(sections));
        }
    }

    /// The oldest unread output, if any.
    pub fn try_recv_output(&self) -> Option<TickOutput> {
        lock(&self.outbox).pop_front()
    }

    /// Every unread output, oldest first.
    pub fn drain_outputs(&self) -> Vec<TickOutput> {
        lock(&self.outbox).drain(..).collect()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static SYSTEMS: [System<Avatar>; 1] = [apply_edits::<Avatar>];
const SCHEDULE: Schedule<Avatar> = Schedule::new(&SYSTEMS);

fn run(
    config: BridgeConfig,
    rx: Receiver<Message>,
    ready: Sender<Vec<EntityId>>,
    outbox: &Queue,
    stop: &AtomicBool,
) {
    let BridgeConfig {
        seed,
        source,
        actors,
        clock,
    } = config;
    let mut world: World<Avatar> = World::with_terrain(seed, source);
    let ids: Vec<EntityId> = actors
        .into_iter()
        .map(|at| world.spawn(Avatar { at }))
        .collect();
    let _ = ready.send(ids);

    let start = clock.now_nanos();
    let mut commands: Vec<InputCommand> = Vec::new();
    let mut requested: BTreeSet<SectionIndex> = BTreeSet::new();
    while !stop.load(Ordering::Acquire) {
        let elapsed = clock.now_nanos().saturating_sub(start);
        let mut ran = 0;
        while ran < MAX_CATCH_UP && tick_to_nanos(world.tick() + 1) <= elapsed {
            while let Ok(message) = rx.try_recv() {
                match message {
                    Message::Input(c) => commands.extend(c),
                    Message::Sections(s) => requested.extend(s),
                }
            }
            let output = step_once(&mut world, &commands, &requested);
            commands.clear();
            requested.clear();
            push(outbox, output);
            ran += 1;
        }
        if ran == 0 {
            clock.sleep_until(start.saturating_add(tick_to_nanos(world.tick() + 1)));
        }
    }
}

fn step_once(
    world: &mut World<Avatar>,
    commands: &[InputCommand],
    requested: &BTreeSet<SectionIndex>,
) -> TickOutput {
    let tick = world.tick();
    let world_root = advance_tick(world, SCHEDULE, &encode_commands(commands));
    let rejections = world.rejections().to_vec();

    let rejected: BTreeSet<u32> = rejections.iter().map(|r| r.index).collect();
    let mut touched = requested.clone();
    for (i, command) in commands.iter().enumerate() {
        if rejected.contains(&u32::try_from(i).unwrap_or(u32::MAX)) {
            continue;
        }
        match *command {
            InputCommand::SetVoxel { at, .. }
            | InputCommand::Mine { at, .. }
            | InputCommand::Place { at, .. } => touched.extend(at.locate().map(|(s, _)| s)),
            InputCommand::FillBox { min, max, .. } => {
                // Accepted, so at most MAX_FILL_VOLUME voxels.
                for x in min.x.min(max.x)..=min.x.max(max.x) {
                    for y in min.y.min(max.y)..=min.y.max(max.y) {
                        for z in min.z.min(max.z)..=min.z.max(max.z) {
                            touched.extend(VoxelCoord::new(x, y, z).locate().map(|(s, _)| s));
                        }
                    }
                }
            }
        }
    }
    let dirty_sections = match world.terrain() {
        Some(terrain) => touched
            .into_iter()
            .map(|s| (s, Arc::from(terrain.section_canonical(s))))
            .collect(),
        None => Vec::new(),
    };
    let entities = world
        .iter()
        .map(|(id, a)| EntitySnapshot { id, at: a.at })
        .collect();
    TickOutput {
        tick,
        world_root,
        rejections,
        dirty_sections,
        entities,
        coalesced: 0,
        rejections_dropped: 0,
    }
}

/// Appends `output`, folding the oldest into the next when full.
fn push(outbox: &Queue, output: TickOutput) {
    let mut queue = lock(outbox);
    queue.push_back(output);
    if queue.len() > OUTPUT_CAPACITY {
        let old = queue.pop_front().expect("queue is non-empty");
        let next = queue.front_mut().expect("queue is non-empty");
        fold(old, next);
    }
}

fn fold(old: TickOutput, next: &mut TickOutput) {
    let mut sections: BTreeMap<SectionIndex, Arc<[u8]>> = old.dirty_sections.into_iter().collect();
    sections.extend(std::mem::take(&mut next.dirty_sections));
    next.dirty_sections = sections.into_iter().collect();

    let mut rejections = old.rejections;
    rejections.append(&mut next.rejections);
    let excess = rejections.len().saturating_sub(MAX_REJECTIONS);
    rejections.drain(..excess);
    next.rejections = rejections;

    next.coalesced += old.coalesced + 1;
    next.rejections_dropped += old.rejections_dropped + excess as u64;
}
