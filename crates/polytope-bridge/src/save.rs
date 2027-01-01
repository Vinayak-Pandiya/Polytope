//! Saving on the sim thread -- `PLAN.md` F5, `SPEC.md` section 10.
//!
//! The sim thread owns the save: a [`Persister`] over one redb file. Presentation
//! names a path and asks ([`Bridge::open_save`](crate::Bridge::open_save),
//! `save_now`, `quit`); it never touches the store.
//!
//! # What is written when (SPEC silent; this decision)
//!
//! * Every tick with input queues its delta record. The queue is committed once a
//!   second ([`FLUSH_EVERY`]), not once a tick: a commit waits for the disk, and
//!   the tick must not. A kill loses at most that second.
//! * A checkpoint (snapshot, verified, then compaction) runs every
//!   [`CHECKPOINT_EVERY`] ticks (5 minutes), on `save_now`, when a world is
//!   created, on `quit` and when the bridge is dropped. This is the interval ROADMAP
//!   Q14 asks for: idle ticks are not in the log, so without one a world left alone
//!   for 30 days would not load.
//! * After a failure the log has a gap, so nothing more is appended. The file is
//!   closed, and reopened (redb refuses all work after an I/O error until then)
//!   for a checkpoint, which needs no log, every [`RETRY_EVERY`] ticks and
//!   whenever the player asks. The sim goes on; the error stays in [`SaveStatus`]
//!   until a checkpoint succeeds.
//!
//! # A loaded file is never written to (SPEC silent; this decision)
//!
//! A file can load and still hold damage that redb only meets when it writes,
//! and there it panics, twice, which aborts the process. So what a load gives is
//! written to a new file (`<save>.redb.new`), which then replaces the save; the
//! file as it was is kept as `<save>.redb.bak`, one generation only. It is copied
//! (to `<save>.redb.loading`) before redb opens it, because redb repairs a save
//! left by a killed process in place.
//!
//! # Refusing
//!
//! A save of another seed, chunk, format or world generation, a damaged one and one
//! open elsewhere are each an error that names the file, and the file is left as it
//! was: no world is ever generated over it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use polytope_sim_core::{Player, TICK_HZ, TickInput, VoxelCoord, World};
use polytope_worldgen::ChunkDescriptor;
use polytope_worldgen::layout::initial_chunk;
use polytope_worldtool::persist::PersistError;
use polytope_worldtool::persister::{Persister, RedbStore, Setup, saved_world};

/// Ticks between commits of the input log.
pub const FLUSH_EVERY: u64 = TICK_HZ;
/// Ticks between checkpoints.
pub const CHECKPOINT_EVERY: u64 = 5 * 60 * TICK_HZ;
/// Ticks until the next attempt after a failed save.
pub const RETRY_EVERY: u64 = 30 * TICK_HZ;

/// Whether a save has to be there already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveMode {
    /// Start a new world; refused if the file exists.
    New,
    /// Load a world; refused if there is none.
    Load,
    /// Load the world if there is one, else start it.
    LoadOrNew,
}

/// Which save to open, for [`Bridge::open_save`](crate::Bridge::open_save).
#[derive(Clone, Debug)]
pub struct SaveRequest {
    /// The save file. Its directory is created for a new world.
    pub path: PathBuf,
    pub mode: SaveMode,
    /// The seed of a new world. A loaded one must have it; `None` takes the save's.
    pub seed: Option<u64>,
    /// The initial-world chunk, by the same rule.
    pub chunk: Option<u32>,
    /// Where the player of a new world stands.
    pub spawn: VoxelCoord,
}

/// Seed and initial-world chunk of a new world that names none.
pub const DEFAULT_WORLD: (u64, u32) = (42, 0);

/// How saving is going.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveStatus {
    /// The tick of the last checkpoint this session wrote.
    pub saved: Option<u64>,
    /// Why the world is not being saved right now, for the player to read. Cleared
    /// by the next checkpoint that succeeds.
    pub error: Option<String>,
    /// `save_now` requests answered so far (see `saved` and `error` for how).
    pub answered: u64,
}

pub(crate) type Status = Arc<Mutex<SaveStatus>>;

pub(crate) fn lock(status: &Status) -> std::sync::MutexGuard<'_, SaveStatus> {
    status.lock().unwrap_or_else(|e| e.into_inner())
}

/// A save opened and identified, not yet loaded. An existing one is open to read
/// only: it is not written to before all of it has loaded.
pub(crate) struct Opened {
    path: PathBuf,
    store: RedbStore,
    descriptor: ChunkDescriptor,
    pub seed: u64,
    pub chunk: u32,
}

/// redb trusts a file it opens and may panic on a damaged one; that is an error
/// like any other here.
fn guarded<T>(path: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(format!("{}: this save is damaged", path.display())))
}

pub(crate) fn open(request: &SaveRequest) -> Result<Opened, String> {
    guarded(&request.path, || open_unguarded(request))
}

fn open_unguarded(request: &SaveRequest) -> Result<Opened, String> {
    let path = &request.path;
    let say = |why: &dyn std::fmt::Display| format!("{}: {why}", path.display());
    let size = match std::fs::metadata(path) {
        Ok(m) => Some(m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(say(&e)),
    };
    match (request.mode, size) {
        (SaveMode::New, Some(_)) => return Err(say(&"there is already a file with this name")),
        (SaveMode::Load, None) => return Err(say(&"there is no save here")),
        // redb would make a new database of it.
        (_, Some(0)) => return Err(say(&"this save is damaged (the file is empty)")),
        _ => {}
    }
    let given = (request.seed, request.chunk);
    let new = (
        given.0.unwrap_or(DEFAULT_WORLD.0),
        given.1.unwrap_or(DEFAULT_WORLD.1),
    );
    // Before anything is created.
    if size.is_none() {
        initial_chunk(new.0, new.1).ok_or_else(|| say(&no_chunk(new.1)))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| say(&e))?;
        }
    }
    // The bytes as they are, before redb may repair the file in place (a save left
    // by a killed process): this copy, not the repaired file, becomes the `.bak`.
    let copied = match size {
        Some(_) => std::fs::copy(path, path.with_extension("redb.loading")).map(|_| ()),
        None => Ok(()),
    };
    let store = match size {
        None => RedbStore::open(path),
        Some(_) => RedbStore::open_to_read(path),
    }
    // A file open elsewhere cannot be copied on Windows; the open says why better.
    .map_err(|e| say(&e))?;
    copied.map_err(|e| say(&e))?;
    let (seed, chunk) = match saved_world(&store).map_err(|e| say(&e))? {
        Some((seed, chunk)) => {
            if let Some(given) = given.0.filter(|g| *g != seed) {
                return Err(say(&PersistError::SeedMismatch { saved: seed, given }));
            }
            if let Some(given) = given.1.filter(|g| *g != chunk) {
                return Err(say(&format!(
                    "this save is of chunk {chunk}, not chunk {given}"
                )));
            }
            (seed, chunk)
        }
        None if request.mode == SaveMode::Load => return Err(say(&"there is no world in it")),
        None => new,
    };
    let descriptor = initial_chunk(seed, chunk).ok_or_else(|| say(&no_chunk(chunk)))?;
    Ok(Opened {
        path: path.clone(),
        store,
        descriptor,
        seed,
        chunk,
    })
}

fn no_chunk(chunk: u32) -> String {
    format!("chunk {chunk} is outside the initial world")
}

type SetupFn = Box<dyn Fn() -> Setup<Player>>;

/// The save of the running world. Lives on the sim thread.
pub(crate) struct Save {
    path: PathBuf,
    descriptor: ChunkDescriptor,
    setup: SetupFn,
    /// `None` after a failure: the log has a gap until a checkpoint succeeds.
    persister: Option<Persister<RedbStore, Player>>,
    /// Records are queued that no commit has written.
    unflushed: bool,
    /// The tick of the next checkpoint.
    next: u64,
    status: Status,
}

impl Save {
    /// Loads the world, or makes it and writes its first checkpoint.
    pub fn load(
        opened: Opened,
        setup: SetupFn,
        status: Status,
    ) -> Result<(Save, World<Player>), String> {
        let Opened {
            path,
            store,
            descriptor,
            ..
        } = opened;
        let mut save = Save {
            path,
            descriptor,
            setup,
            persister: None,
            unflushed: false,
            next: 0,
            status,
        };
        // In a statement of its own: this closes the file, to open it again to write.
        let world = guarded(&save.path, || {
            let world = save.persister_over(store).load(None);
            world.map_err(|e| save.say(&e))
        })?;
        if world.is_empty() {
            return Err(save.say(&"this save is damaged (it holds no player)"));
        }
        guarded(&save.path, || save.rewrite(&world))?;
        let store = RedbStore::open(&save.path).map_err(|e| save.say(&e))?;
        save.persister = Some(save.persister_over(store));
        save.next = world.tick() + CHECKPOINT_EVERY;
        if world.tick() == 0 {
            save.checkpoint(&world)?;
        }
        Ok((save, world))
    }

    /// Replaces the save with a new file holding `world` (see the module docs).
    fn rewrite(&self, world: &World<Player>) -> Result<(), String> {
        let fresh = self.path.with_extension("redb.new");
        match std::fs::remove_file(&fresh) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(self.say(&e)),
            _ => {}
        }
        let store = RedbStore::open(&fresh).map_err(|e| self.say(&e))?;
        let mut p = self.persister_over(store);
        // Twice: both snapshot slots, so there is one to fall back on.
        for _ in 0..2 {
            p.checkpoint(world).map_err(|e| self.say(&e))?;
        }
        drop(p);
        let before = self.path.with_extension("redb.loading");
        // A new world has no `.loading`; then there is nothing to keep.
        let kept = match std::fs::rename(&before, self.path.with_extension("redb.bak")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
        kept.and_then(|()| std::fs::rename(&fresh, &self.path))
            .map_err(|e| self.say(&e))
    }

    fn say(&self, why: &dyn std::fmt::Display) -> String {
        format!("{}: {why}", self.path.display())
    }

    fn persister_over(&self, store: RedbStore) -> Persister<RedbStore, Player> {
        let chunk = self.descriptor.id().0;
        Persister::new(store, chunk, self.descriptor.clone(), (self.setup)(), 0)
    }

    /// Takes note of the inputs `world` has just run, and writes what is due.
    pub fn after_tick(&mut self, world: &World<Player>, inputs: &[(u64, Vec<u8>)]) {
        if let Some(p) = &mut self.persister {
            let mut result = Ok(());
            for (at, bytes) in inputs {
                result = result.and_then(|()| p.record(world, *at, &TickInput::new(bytes.clone())));
                self.unflushed = true;
            }
            if self.unflushed && world.tick().is_multiple_of(FLUSH_EVERY) {
                result = result.and_then(|()| p.flush());
                self.unflushed = false;
            }
            if let Err(e) = result {
                self.failed(world.tick(), &e);
            }
        }
        if world.tick() >= self.next {
            // The status carries a failure.
            let _ = self.checkpoint(world);
        }
    }

    fn failed(&mut self, tick: u64, why: &dyn std::fmt::Display) -> String {
        let message = self.say(why);
        self.persister = None;
        self.next = tick + RETRY_EVERY;
        lock(&self.status).error = Some(message.clone());
        message
    }

    /// Writes the whole state, reopening the file after an earlier failure.
    pub fn checkpoint(&mut self, world: &World<Player>) -> Result<(), String> {
        let tick = world.tick();
        match self.try_checkpoint(world) {
            Ok(p) => {
                self.persister = Some(p);
                self.unflushed = false;
                self.next = tick + CHECKPOINT_EVERY;
                let mut status = lock(&self.status);
                status.saved = Some(tick);
                status.error = None;
                Ok(())
            }
            Err(e) => Err(self.failed(tick, &e)),
        }
    }

    fn try_checkpoint(
        &mut self,
        world: &World<Player>,
    ) -> Result<Persister<RedbStore, Player>, PersistError> {
        let mut p = match self.persister.take() {
            Some(p) => p,
            None => self.persister_over(RedbStore::open(&self.path)?),
        };
        broken_for_test(&self.path)?;
        p.checkpoint(world)?;
        Ok(p)
    }
}

/// A file `<save>.broken` makes every checkpoint fail, in this crate's tests only.
fn broken_for_test(save: &Path) -> Result<(), PersistError> {
    if cfg!(test) && save.with_extension("broken").exists() {
        return Err(PersistError::VerifyMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
