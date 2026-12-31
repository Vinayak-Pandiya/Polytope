//! Save, load and quit (`PLAN.md` F5): the commands a menu sends, and what came of
//! them. No widgets, and nothing here touches a file: the bridge does.
//!
//! A screen writes a [`SaveCommand`] and reads [`SaveState`]. A world is named by
//! its directory, as `--save` names it; the file inside is the bridge's.
//!
//! A world whose last save failed is not thrown away on the first request: closing
//! the window, `Quit`, `New` and `Load` then report the failure and change nothing,
//! and the second one in a row goes ahead without saving.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowCloseRequested};
use polytope_bridge::{Bridge, Clock, InputCommand, SaveMode, SaveRequest, SaveStatus, VoxelCoord};

use crate::clock::InstantClock;
use crate::edit::Hud;
use crate::input::SentIntent;
use crate::world::{Sim, Streaming};

/// What a menu can ask for.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub enum SaveCommand {
    SaveNow,
    /// Save, then close the game.
    Quit,
    /// Save this world, then start one in directory `dir`, which must not hold one.
    New {
        dir: PathBuf,
        seed: u64,
    },
    /// Save this world, then go on with the one in directory `dir`.
    Load {
        dir: PathBuf,
    },
}

/// The save of the running world, and what came of the last command.
#[derive(Resource, Default)]
pub struct SaveState {
    /// The directory of the running world; `None` if it is not being saved.
    pub dir: Option<PathBuf>,
    /// The outcome of the last command, in words for the player: `Err` also when an
    /// automatic save fails. Changes only with a new outcome.
    pub last: Option<Result<String, String>>,
    /// What the bridge said when last looked at.
    status: SaveStatus,
    /// Leaving this world has failed once to save it: the next request leaves anyway.
    leave_unsaved: bool,
}

impl SaveState {
    pub fn new(dir: Option<PathBuf>) -> Self {
        SaveState { dir, ..default() }
    }
}

/// Where the player of a new world appears.
#[derive(Resource)]
pub struct Spawn(pub VoxelCoord);

pub struct SavePlugin;

impl Plugin for SavePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<SaveCommand>()
            .add_systems(PreUpdate, (close_requested, obey, report).chain())
            .add_systems(Last, save_on_exit);
    }
}

/// Opens the world in `dir`. The error is one line for the player.
pub fn open_world(
    dir: &std::path::Path,
    mode: SaveMode,
    (seed, chunk): (Option<u64>, Option<u32>),
    spawn: VoxelCoord,
) -> Result<Sim, String> {
    let clock = Arc::new(InstantClock::new());
    let origin = clock.now_nanos();
    let request = SaveRequest {
        path: dir.join("world.redb"),
        mode,
        seed,
        chunk,
        spawn,
    };
    let bridge = Bridge::open_save(&request, clock.clone())?;
    let player = bridge.actors().first().copied();
    // The saved player keeps the intent it was saved with, and no key is held yet.
    if let Some(actor) = player {
        bridge.send_input(vec![InputCommand::Move {
            actor,
            dir: [0; 3],
            jump: false,
        }]);
    }
    Ok(Sim {
        bridge,
        clock,
        origin,
        player,
    })
}

fn close_requested(
    mut closing: MessageReader<WindowCloseRequested>,
    mut commands: MessageWriter<SaveCommand>,
) {
    if closing.read().count() > 0 {
        commands.write(SaveCommand::Quit);
    }
}

/// Saves the running world and ends it, or says why not.
fn leave(sim: &mut Sim, state: &mut SaveState) -> Result<(), String> {
    match sim.bridge.quit() {
        Err(why) if !state.leave_unsaved => {
            state.leave_unsaved = true;
            Err(format!("Not saved: {why}. Ask again to go without saving."))
        }
        _ => Ok(()),
    }
}

/// Opens the world in `dir`, then leaves the running one: in that order, so a
/// refused one costs nothing. If leaving fails, a world just made is removed
/// again, so the same request works next time.
fn switch(
    dir: &std::path::Path,
    mode: SaveMode,
    seed: Option<u64>,
    spawn: VoxelCoord,
    leave: impl FnOnce() -> Result<(), String>,
) -> Result<Sim, String> {
    let new = open_world(dir, mode, (seed, None), spawn)?;
    if let Err(why) = leave() {
        // Closed first: dropping it saves once more.
        drop(new);
        if mode == SaveMode::New {
            // `New` was refused if a file was there, so these are its own.
            for file in ["world.redb", "world.redb.bak"] {
                let _ = std::fs::remove_file(dir.join(file));
            }
            let _ = std::fs::remove_dir(dir);
        }
        return Err(why);
    }
    Ok(new)
}

// shortcut: blocks the frame for a world's cold start, a second or two; move
// `open_world` to a thread if a loading screen should animate.
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource.
fn obey(
    mut requests: MessageReader<SaveCommand>,
    mut commands: Commands,
    mut sim: ResMut<Sim>,
    mut state: ResMut<SaveState>,
    mut streaming: ResMut<Streaming>,
    mut sent: ResMut<SentIntent>,
    spawn: Res<Spawn>,
    drawn: Query<Entity, With<Mesh3d>>,
    mut exit: MessageWriter<AppExit>,
) {
    for request in requests.read() {
        let (dir, mode, seed) = match request {
            SaveCommand::SaveNow => {
                if state.dir.is_some() {
                    sim.bridge.save_now();
                } else {
                    state.last = Some(Err("This world has no save.".into()));
                }
                continue;
            }
            SaveCommand::Quit => {
                match leave(&mut sim, &mut state) {
                    Ok(()) => _ = exit.write(AppExit::Success),
                    Err(why) => state.last = Some(Err(why)),
                }
                continue;
            }
            SaveCommand::New { dir, seed } => (dir, SaveMode::New, Some(*seed)),
            SaveCommand::Load { dir } => (dir, SaveMode::Load, None),
        };
        let opened = switch(dir, mode, seed, spawn.0, || leave(&mut sim, &mut state));
        match opened {
            Ok(new) => {
                *sim = new;
                *state = SaveState::new(Some(dir.clone()));
                state.last = Some(Ok(match mode {
                    SaveMode::New => "New world started.".into(),
                    _ => "World loaded.".into(),
                }));
                // Everything drawn was a copy of the old world.
                *streaming = Streaming::default();
                *sent = SentIntent::default();
                for entity in &drawn {
                    commands.entity(entity).despawn();
                }
            }
            Err(why) => state.last = Some(Err(why)),
        }
    }
}

/// Turns the bridge's save status into an outcome, and shows outcomes.
fn report(
    sim: Res<Sim>,
    mut state: ResMut<SaveState>,
    mut hud: ResMut<Hud>,
    time: Res<Time>,
    mut shown: Local<Option<Result<String, String>>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let status = sim.bridge.save_status();
    if status != state.status {
        let asked = status.answered != state.status.answered;
        match &status.error {
            Some(why) if asked || state.status.error.is_none() => {
                // A failed `leave` has already said more.
                if !state.leave_unsaved || asked {
                    state.last = Some(Err(format!("Not saved: {why}")));
                }
            }
            Some(_) => {}
            None => {
                state.leave_unsaved = false;
                if asked || state.status.error.is_some() {
                    state.last = Some(Ok("Saved.".into()));
                }
            }
        }
        state.status = status;
    }
    if state.last != *shown {
        shown.clone_from(&state.last);
        let (text, title) = match &*shown {
            Some(Ok(text)) => (text.clone(), "Polytope".into()),
            Some(Err(why)) => {
                error!("{why}");
                (why.clone(), format!("Polytope - {why}"))
            }
            None => return,
        };
        hud.message = text;
        hud.at = time.elapsed_secs();
        // The message fades; the title stays until something works again.
        if let Ok(mut window) = windows.single_mut() {
            window.title = title;
        }
    }
}

/// However the game ends (Ctrl-C and `--screenshot` too), the world is saved; the
/// process fails if it was not. (Dropping the bridge tries again and prints why.)
fn save_on_exit(
    mut sim: ResMut<Sim>,
    mut exit: ParamSet<(MessageReader<AppExit>, MessageWriter<AppExit>)>,
) {
    if exit.p0().read().count() > 0 && sim.bridge.quit().is_err() {
        exit.p1().write(AppExit::error());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(sim: Sim, dir: Option<PathBuf>) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, SavePlugin))
            .add_message::<WindowCloseRequested>()
            .insert_resource(sim)
            .insert_resource(SaveState::new(dir))
            .insert_resource(Spawn(VoxelCoord::new(512, 150, 600)))
            .init_resource::<Streaming>()
            .init_resource::<SentIntent>()
            .init_resource::<Hud>();
        app
    }

    fn ask(app: &mut App, command: SaveCommand) -> Result<String, String> {
        app.world_mut().resource_mut::<SaveState>().last = None;
        app.world_mut().write_message(command);
        for _ in 0..6000 {
            app.update();
            if let Some(last) = &app.world().resource::<SaveState>().last {
                return last.clone();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no outcome");
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "generates worlds; run with --release")]
    fn a_new_world_is_removed_if_the_old_one_cannot_be_left() {
        let dir = std::env::temp_dir().join(format!("pt-f5-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spawn = VoxelCoord::new(512, 150, 600);
        let new = |leave: Result<(), String>| switch(&dir, SaveMode::New, Some(6), spawn, || leave);
        assert_eq!(new(Err("Not saved".into())).err().unwrap(), "Not saved");
        assert!(!dir.exists());
        // Asked again, it is not refused as already there.
        let sim = new(Ok(())).unwrap();
        assert_eq!(sim.bridge.saved_world(), Some((6, 0)));
        drop(sim);
        // Loaded without naming a seed, the save says which world it is.
        let sim = open_world(&dir, SaveMode::Load, (None, None), spawn).unwrap();
        assert_eq!(sim.bridge.saved_world(), Some((6, 0)));
        drop(sim);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The menu's round trip, on the real generated world and the real clock.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "generates worlds; run with --release")]
    fn new_save_load_and_quit_by_command() {
        let root = std::env::temp_dir().join(format!("pt-f5-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        let spawn = VoxelCoord::new(512, 150, 600);
        let sim = open_world(&a, SaveMode::LoadOrNew, (Some(5), None), spawn).unwrap();
        let mut app = app(sim, Some(a.clone()));

        let asked = std::time::Instant::now();
        assert_eq!(ask(&mut app, SaveCommand::SaveNow).unwrap(), "Saved.");
        println!("SaveNow answered after {:?}", asked.elapsed());
        let drawn = app.world_mut().spawn(Mesh3d::default()).id();
        // Refused: the running world stays.
        let why = ask(&mut app, SaveCommand::Load { dir: b.clone() }).unwrap_err();
        assert!(why.contains("there is no save here"), "{why}");
        let new = |dir: &PathBuf| SaveCommand::New {
            dir: dir.clone(),
            seed: 6,
        };
        let why = ask(&mut app, new(&a)).unwrap_err();
        assert!(why.contains("already a file"), "{why}");
        assert_eq!(app.world().resource::<SaveState>().dir, Some(a.clone()));
        assert!(app.world().get_entity(drawn).is_ok());

        ask(&mut app, new(&b)).unwrap();
        assert_eq!(app.world().resource::<SaveState>().dir, Some(b));
        assert!(app.world().get_entity(drawn).is_err(), "the old world's");
        ask(&mut app, SaveCommand::Load { dir: a }).unwrap();
        assert!(app.world().resource::<Sim>().bridge.first_tick() > 0);

        app.world_mut().write_message(SaveCommand::Quit);
        app.update();
        assert_eq!(app.should_exit(), Some(AppExit::Success));
        let bridge = &app.world().resource::<Sim>().bridge;
        assert!(bridge.save_status().saved > Some(bridge.first_tick()));
        drop(app);
        let _ = std::fs::remove_dir_all(&root);
    }
}
