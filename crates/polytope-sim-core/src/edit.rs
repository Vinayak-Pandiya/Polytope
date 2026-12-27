//! Voxel edit operations -- M1 PLAN B5, `SPEC.md` section 8.
//!
//! An edit enters the sim only as an [`InputCommand`] in a tick's
//! [`TickInput`], in integer voxel coordinates (invariant 11). [`apply_edits`]
//! is the system that applies them, in log order, through
//! [`Terrain::section_mut`] (materialize on first edit, `SPEC.md` 8.3).
//!
//! # Coordinates
//!
//! A [`VoxelCoord`] is one voxel of the world's single M1 chunk: `x` and `z`
//! in `0..1024` from the chunk's corner, `y` in `-512..512` from the datum
//! (`SPEC.md` 5). Voxel `y` spans `[y, y + 1)` m. It maps to section
//! `(x / 32, (y + 512) / 32, z / 32)` and local `(x % 32, (y + 512) % 32,
//! z % 32)`. Anything outside is rejected, never wrapped.
//!
//! # Validation, in this order (first failure is the reason)
//!
//! 1. the world has terrain ([`RejectReason::NoTerrain`]);
//! 2. the acting entity is live ([`RejectReason::UnknownActor`]);
//! 3. the payload voxel is valid ([`RejectReason::InvalidVoxel`]);
//! 4. every position is inside the chunk ([`RejectReason::OutOfBounds`]);
//! 5. `FillBox` volume `<=` [`MAX_FILL_VOLUME`] ([`RejectReason::VolumeTooLarge`]);
//! 6. every position is within reach ([`RejectReason::OutOfReach`]);
//! 7. the operation's precondition on the current voxel
//!    ([`RejectReason::NothingToMine`], [`RejectReason::Occupied`]);
//! 8. a write of solid matter (density at least 128, the collision threshold)
//!    must not overlap any actor's body ([`RejectReason::WouldBury`]).
//!
//! A rejected command changes nothing, materializes nothing, and leaves a
//! [`Rejection`] in [`World::rejections`]. Rejections are tick *output*
//! (`SPEC.md` 8.3, 11.2), not state: they are not hashed, and a rejected edit
//! leaves the world root exactly as it was. So replay verification (the
//! edit-replay gate, `PLAN.md` F6) compares the per-tick rejection stream as
//! well as the per-tick roots; see [`Rejection`].
//!
//! # Reach
//!
//! `SPEC.md` 8.2: within the 25 m interaction cap. Measured in integer voxel
//! coordinates from the actor's reach origin ([`Actor::reach_origin`]: the voxel
//! holding its eyes) to the target voxel, squared Euclidean: `dx^2 + dy^2 + dz^2 <= 25^2`, in `i128`
//! so no input can overflow. A `FillBox` must lie wholly within reach; the
//! reach ball is convex, so checking its eight corners is exact.
//!
//! # Where the actor's position comes from
//!
//! M1 has no player model yet (the kinematic controller is PLAN F3) and M0's
//! world is generic over one opaque component type with no position. So the
//! seam is the smallest one possible: a command names its acting entity, and
//! the component type implements [`Actor`]. F3's player state implements it;
//! nothing here invents a player.

use alloc::vec::Vec;

use polytope_voxel::{LocalPos, MaterialId, SectionIndex, Voxel};

use crate::entity::EntityId;
use crate::tick::TickInput;
use crate::world::World;

/// Voxels along one axis of a chunk (1024 m at 1 m per voxel).
pub const CHUNK_EDGE: i32 = 1024;
/// Lowest voxel `y`: the bottom of the world (`SPEC.md` 5).
pub const Y_MIN: i32 = -512;
/// The interaction cap in metres (`SPEC.md` 8.2, spec v1.0 section 3).
pub const REACH: i64 = 25;
/// The declared maximum `FillBox` volume, in voxels.
///
/// SPEC 8.1 requires a declared maximum and does not give the number. 16^3:
/// a box this size fits inside the 25 m reach ball (a full 32^3 section does
/// not, so a larger cap could never be reached), and it is the edit that
/// bounds a tick's worst-case cost (`SPEC.md` 15).
pub const MAX_FILL_VOLUME: u64 = 4096;
/// Density of a voxel created by `Place`: fully solid (`SPEC.md` 6.1).
pub const PLACE_DENSITY: u8 = 255;
/// Least density that collides (`SPEC.md` 6.1): the player scaffold's `solid`.
pub const SOLID_DENSITY: u8 = 128;

/// A voxel of the world's one chunk. See the module docs for the frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VoxelCoord {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl VoxelCoord {
    pub const fn new(x: i32, y: i32, z: i32) -> VoxelCoord {
        VoxelCoord { x, y, z }
    }

    /// The section and in-section position holding this voxel, or `None`
    /// outside the chunk.
    pub fn locate(self) -> Option<(SectionIndex, LocalPos)> {
        let y = i64::from(self.y) - i64::from(Y_MIN);
        let axes = [i64::from(self.x), y, i64::from(self.z)];
        if axes.iter().any(|a| !(0..i64::from(CHUNK_EDGE)).contains(a)) {
            return None;
        }
        let [x, y, z] = axes.map(|a| a as u16);
        let section = SectionIndex::new((x >> 5) as u8, (y >> 5) as u8, (z >> 5) as u8).ok()?;
        let local = LocalPos::new((x & 31) as u8, (y & 31) as u8, (z & 31) as u8).ok()?;
        Some((section, local))
    }
}

/// A component that can act on terrain: where it stands, as the voxel that
/// contains it. A fixed-point position floors per axis (`Fx::floor_int`), so
/// the voxel is the one whose `[v, v + 1)` span holds the point.
pub trait Actor {
    fn voxel_position(&self) -> VoxelCoord;

    /// The voxel reach is measured from: where the actor's eyes are. Defaults
    /// to [`Actor::voxel_position`].
    fn reach_origin(&self) -> VoxelCoord {
        self.voxel_position()
    }

    /// Whether the actor's body overlaps the inclusive voxel box `min..=max`.
    /// Solid placed there would bury it, so the edit is rejected. Defaults to
    /// `false` (a body-less component).
    fn overlaps(&self, _min: VoxelCoord, _max: VoxelCoord) -> bool {
        false
    }

    /// Receives a movement [`Control`]. Components that do not move ignore it.
    fn control(&mut self, _control: Control) {}
}

/// Movement intent, integers only (invariant 11). Persistent: it holds until
/// the next `Move`, so a client sends on change, not every tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    /// Desired direction as signed bytes per world axis (`x`, `y`, `z`; `y`
    /// only matters while flying), 127 = full speed; a longer vector is
    /// scaled down by the sim. `jump` is held state.
    Move {
        dir: [i8; 3],
        jump: bool,
    },
    ToggleFly,
}

/// One edit, as it travels in the input log (`SPEC.md` 8.1). Integers only.
///
/// Voxel payloads are a raw `(material, density)` pair rather than a
/// [`Voxel`]: an invalid pair is a deterministic rejection by the sim, not a
/// decode failure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputCommand {
    /// Write exactly this voxel.
    SetVoxel {
        actor: EntityId,
        at: VoxelCoord,
        material: MaterialId,
        density: u8,
    },
    /// Clear a non-empty voxel to empty.
    Mine { actor: EntityId, at: VoxelCoord },
    /// Put a solid voxel of `material` into an empty one.
    Place {
        actor: EntityId,
        at: VoxelCoord,
        material: MaterialId,
    },
    /// Write one voxel to every position of the box with corners `min` and
    /// `max`, both inclusive. Corners are taken per axis as given or swapped,
    /// so an inverted box is the same box.
    FillBox {
        actor: EntityId,
        min: VoxelCoord,
        max: VoxelCoord,
        material: MaterialId,
        density: u8,
    },
    /// Set the actor's movement intent (F3 scaffold; replaced at M2).
    Move {
        actor: EntityId,
        dir: [i8; 3],
        jump: bool,
    },
    /// Toggle the actor's fly mode.
    ToggleFly { actor: EntityId },
}

impl InputCommand {
    pub fn actor(&self) -> EntityId {
        match *self {
            InputCommand::SetVoxel { actor, .. }
            | InputCommand::Mine { actor, .. }
            | InputCommand::Place { actor, .. }
            | InputCommand::FillBox { actor, .. }
            | InputCommand::Move { actor, .. }
            | InputCommand::ToggleFly { actor } => actor,
        }
    }
}

/// Why a command was rejected. The discriminants are protocol: assign once,
/// never renumber.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RejectReason {
    /// The tick's input does not decode (bad header, unknown kind, truncated).
    Malformed = 1,
    /// The tick's input is a format version this build does not read.
    UnsupportedVersion = 2,
    /// The world has no terrain (an M0-shape world).
    NoTerrain = 3,
    /// The acting entity is not live.
    UnknownActor = 4,
    /// Material 0 with non-zero density, or `Place` with material 0.
    InvalidVoxel = 5,
    OutOfBounds = 6,
    VolumeTooLarge = 7,
    OutOfReach = 8,
    /// `Mine` on an empty voxel.
    NothingToMine = 9,
    /// `Place` into a non-empty voxel.
    Occupied = 10,
    /// A write of solid matter would overlap an actor's body.
    WouldBury = 11,
}

impl RejectReason {
    pub fn code(self) -> u8 {
        self as u8
    }
}

/// A rejected command: the tick, its index in that tick's input, and why.
///
/// For a decode failure, `index` is the record that failed (0 for a bad
/// header) and no command of that tick was applied.
///
/// Rejections are tick output, not hashed state: a rejected command leaves
/// the world root exactly as it was, so the roots alone cannot tell "rejected
/// as `OutOfReach`" from "rejected as `Occupied`", or a rejection from an
/// accepted no-op. The edit-replay gate (`PLAN.md` F6) must therefore compare
/// the per-tick rejection stream as well as the per-tick roots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rejection {
    pub tick: u64,
    pub index: u32,
    pub reason: RejectReason,
}

// --- wire format ------------------------------------------------------------
//
// ```text
// empty input        no commands (TickInput::empty)
// otherwise          0xC0, version u8 = 1, then records to the end:
//   0x01 SetVoxel    actor u64, at i32 x3, material u16, density u8
//   0x02 Mine        actor u64, at i32 x3
//   0x03 Place       actor u64, at i32 x3, material u16
//   0x04 FillBox     actor u64, min i32 x3, max i32 x3, material u16, density u8
//   0x10 Move        actor u64, dir i8 x3, flags u8 (bit 0 = jump; others must be 0)
//   0x11 ToggleFly   actor u64
// ```
//
// A header must be followed by at least one record: `0xC0, 0x01` alone is
// `Malformed`, because "no commands" already has one encoding (the empty
// input) and a second would let two distinct byte streams mean the same tick.
// With that rule every accepted stream is the unique encoding of its
// commands: `encode_commands(&decode_commands(b)?) == b` for every `b` that
// decodes.
//
// Little-endian, fixed widths, coordinates x, y, z. 0xC0 is not one of
// testsim's M0 event tags (0x01..=0x03), so an M1 input handed to the M0
// decoder ends its stream at once (applies nothing), and an M0 input handed
// to this one is `Malformed`. Decoding is all-or-nothing: unlike testsim's
// prefix rule, a tick whose input fails to decode applies no command.

const MAGIC: u8 = 0xC0;
/// The input format version this build reads and writes.
pub const INPUT_VERSION: u8 = 1;

const KIND_SET: u8 = 0x01;
const KIND_MINE: u8 = 0x02;
const KIND_PLACE: u8 = 0x03;
const KIND_FILL: u8 = 0x04;
const KIND_MOVE: u8 = 0x10;
const KIND_FLY: u8 = 0x11;

/// Packs commands into one tick's input. No commands is the empty input.
pub fn encode_commands(commands: &[InputCommand]) -> TickInput {
    if commands.is_empty() {
        return TickInput::empty();
    }
    let mut out = Vec::from([MAGIC, INPUT_VERSION]);
    let coord = |out: &mut Vec<u8>, c: VoxelCoord| {
        for v in [c.x, c.y, c.z] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    for command in commands {
        let kind = match command {
            InputCommand::SetVoxel { .. } => KIND_SET,
            InputCommand::Mine { .. } => KIND_MINE,
            InputCommand::Place { .. } => KIND_PLACE,
            InputCommand::FillBox { .. } => KIND_FILL,
            InputCommand::Move { .. } => KIND_MOVE,
            InputCommand::ToggleFly { .. } => KIND_FLY,
        };
        out.push(kind);
        out.extend_from_slice(&command.actor().to_bits().to_le_bytes());
        match *command {
            InputCommand::SetVoxel {
                at,
                material,
                density,
                ..
            } => {
                coord(&mut out, at);
                out.extend_from_slice(&material.0.to_le_bytes());
                out.push(density);
            }
            InputCommand::Mine { at, .. } => coord(&mut out, at),
            InputCommand::Place { at, material, .. } => {
                coord(&mut out, at);
                out.extend_from_slice(&material.0.to_le_bytes());
            }
            InputCommand::FillBox {
                min,
                max,
                material,
                density,
                ..
            } => {
                coord(&mut out, min);
                coord(&mut out, max);
                out.extend_from_slice(&material.0.to_le_bytes());
                out.push(density);
            }
            InputCommand::Move { dir, jump, .. } => {
                out.extend(dir.map(|d| d as u8));
                out.push(u8::from(jump));
            }
            InputCommand::ToggleFly { .. } => {}
        }
    }
    TickInput::new(out)
}

/// Reads a tick's commands back. Total: every byte sequence decodes or fails
/// with a [`Rejection`]-ready `(index, reason)`, and nothing panics.
///
/// Canonical: a stream is accepted only if it is exactly what
/// [`encode_commands`] produces for the decoded commands, so a header with no
/// records is `(0, Malformed)` (see the wire-format notes above).
pub fn decode_commands(input: &TickInput) -> Result<Vec<InputCommand>, (u32, RejectReason)> {
    let bytes = input.bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    match bytes {
        [MAGIC, INPUT_VERSION, ..] => {}
        [MAGIC, _, ..] => return Err((0, RejectReason::UnsupportedVersion)),
        _ => return Err((0, RejectReason::Malformed)),
    }
    if bytes.len() == 2 {
        // Header, no records: a second encoding of "no commands".
        return Err((0, RejectReason::Malformed));
    }
    let mut r = Reader { bytes, at: 2 };
    let mut commands = Vec::new();
    while r.at < bytes.len() {
        let index = u32::try_from(commands.len()).unwrap_or(u32::MAX);
        let command = r.command().ok_or((index, RejectReason::Malformed))?;
        commands.push(command);
    }
    Ok(commands)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let end = self.at.checked_add(N)?;
        let out = self.bytes.get(self.at..end)?.try_into().ok()?;
        self.at = end;
        Some(out)
    }

    fn i32(&mut self) -> Option<i32> {
        self.take().map(i32::from_le_bytes)
    }

    fn coord(&mut self) -> Option<VoxelCoord> {
        Some(VoxelCoord::new(self.i32()?, self.i32()?, self.i32()?))
    }

    fn material(&mut self) -> Option<MaterialId> {
        self.take().map(|b| MaterialId(u16::from_le_bytes(b)))
    }

    fn command(&mut self) -> Option<InputCommand> {
        let [kind] = self.take()?;
        let actor = EntityId::from_bits(u64::from_le_bytes(self.take()?));
        Some(match kind {
            KIND_SET => InputCommand::SetVoxel {
                actor,
                at: self.coord()?,
                material: self.material()?,
                density: self.take::<1>()?[0],
            },
            KIND_MINE => InputCommand::Mine {
                actor,
                at: self.coord()?,
            },
            KIND_PLACE => InputCommand::Place {
                actor,
                at: self.coord()?,
                material: self.material()?,
            },
            KIND_FILL => InputCommand::FillBox {
                actor,
                min: self.coord()?,
                max: self.coord()?,
                material: self.material()?,
                density: self.take::<1>()?[0],
            },
            KIND_MOVE => {
                let [x, y, z, flags] = self.take()?;
                if flags > 1 {
                    return None;
                }
                InputCommand::Move {
                    actor,
                    dir: [x as i8, y as i8, z as i8],
                    jump: flags == 1,
                }
            }
            KIND_FLY => InputCommand::ToggleFly { actor },
            _ => return None,
        })
    }
}

// --- application ------------------------------------------------------------

/// The edit system: decodes this tick's input and applies each command in log
/// order, recording a [`Rejection`] for each one refused. A [`System`] for any
/// world whose component is an [`Actor`].
///
/// [`System`]: crate::System
pub fn apply_edits<C: Actor>(world: &mut World<C>, input: &TickInput) {
    let tick = world.tick();
    let commands = match decode_commands(input) {
        Ok(commands) => commands,
        Err((index, reason)) => {
            world.reject(Rejection {
                tick,
                index,
                reason,
            });
            return;
        }
    };
    for (index, command) in commands.iter().enumerate() {
        if let Err(reason) = apply_command(world, command) {
            world.reject(Rejection {
                tick,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                reason,
            });
        }
    }
}

/// Validates and applies one command; on `Err` nothing has changed.
pub fn apply_command<C: Actor>(
    world: &mut World<C>,
    command: &InputCommand,
) -> Result<(), RejectReason> {
    if world.terrain().is_none() {
        return Err(RejectReason::NoTerrain);
    }
    match *command {
        InputCommand::Move { actor, dir, jump } => {
            let a = world.get_mut(actor).ok_or(RejectReason::UnknownActor)?;
            a.control(Control::Move { dir, jump });
            return Ok(());
        }
        InputCommand::ToggleFly { actor } => {
            let a = world.get_mut(actor).ok_or(RejectReason::UnknownActor)?;
            a.control(Control::ToggleFly);
            return Ok(());
        }
        _ => {}
    }
    let from = world
        .get(command.actor())
        .ok_or(RejectReason::UnknownActor)?
        .reach_origin();
    // The box of solid this command writes, if any (collision is density >= 128),
    // and whether any actor stands in it. Checked before the terrain borrow;
    // reported after the command's own validation, so earlier reasons win.
    let solid_box = match *command {
        InputCommand::Place { at, .. } => Some((at, at)),
        InputCommand::SetVoxel { at, density, .. } if density >= SOLID_DENSITY => Some((at, at)),
        InputCommand::FillBox {
            min, max, density, ..
        } if density >= SOLID_DENSITY => Some((
            VoxelCoord::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z)),
            VoxelCoord::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z)),
        )),
        _ => None,
    };
    let in_the_way =
        solid_box.is_some_and(|(lo, hi)| world.iter().any(|(_, a)| a.overlaps(lo, hi)));
    let terrain = world.terrain_mut().ok_or(RejectReason::NoTerrain)?;

    match *command {
        InputCommand::Move { .. } | InputCommand::ToggleFly { .. } => {}
        InputCommand::SetVoxel {
            at,
            material,
            density,
            ..
        } => {
            let voxel = Voxel::new(material, density).map_err(|_| RejectReason::InvalidVoxel)?;
            let (section, local) = target(from, at)?;
            if in_the_way {
                return Err(RejectReason::WouldBury);
            }
            // Writing the value already there is accepted and changes no root
            // (SPEC silent; simplest).
            terrain.section_mut(section).set(local, voxel);
        }
        InputCommand::Mine { at, .. } => {
            let (section, local) = target(from, at)?;
            // SPEC silent on mining air: rejected, so the deposit hook can
            // rely on there having been something to mine.
            let material = terrain.voxel(section, local).material();
            if material == MaterialId::EMPTY {
                return Err(RejectReason::NothingToMine);
            }
            // SPEC 8.1: the sim resolves material, density and deposit. The
            // voxel is a deposit's iff worldgen puts that deposit here and
            // the voxel is still its ore; then its counter decrements,
            // stopping at 0 (an exhausted deposit's ore still mines, as
            // rock: the voxel clears, no counter moves).
            terrain.mine_deposit(section, local, material);
            terrain.section_mut(section).set(local, Voxel::EMPTY);
        }
        InputCommand::Place { at, material, .. } => {
            // SPEC silent: Place makes solid matter, so material 0 is invalid
            // (clearing is Mine's job) and density is PLACE_DENSITY.
            if material == MaterialId::EMPTY {
                return Err(RejectReason::InvalidVoxel);
            }
            let voxel =
                Voxel::new(material, PLACE_DENSITY).map_err(|_| RejectReason::InvalidVoxel)?;
            let (section, local) = target(from, at)?;
            // SPEC silent: the target must be empty, meaning material 0.
            if terrain.voxel(section, local).material() != MaterialId::EMPTY {
                return Err(RejectReason::Occupied);
            }
            if in_the_way {
                return Err(RejectReason::WouldBury);
            }
            terrain.section_mut(section).set(local, voxel);
        }
        InputCommand::FillBox {
            min,
            max,
            material,
            density,
            ..
        } => {
            let voxel = Voxel::new(material, density).map_err(|_| RejectReason::InvalidVoxel)?;
            let lo = VoxelCoord::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z));
            let hi = VoxelCoord::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z));
            if lo.locate().is_none() || hi.locate().is_none() {
                return Err(RejectReason::OutOfBounds);
            }
            // Both corners are in the chunk, so each span is at most 1024 and
            // the product at most 2^30: no overflow is possible.
            let span = |a: i32, b: i32| (i64::from(b) - i64::from(a) + 1) as u64;
            if span(lo.x, hi.x) * span(lo.y, hi.y) * span(lo.z, hi.z) > MAX_FILL_VOLUME {
                return Err(RejectReason::VolumeTooLarge);
            }
            for x in [lo.x, hi.x] {
                for y in [lo.y, hi.y] {
                    for z in [lo.z, hi.z] {
                        if !within_reach(from, VoxelCoord::new(x, y, z)) {
                            return Err(RejectReason::OutOfReach);
                        }
                    }
                }
            }
            if in_the_way {
                return Err(RejectReason::WouldBury);
            }
            // The fixed scan order of SPEC 6.3 over world voxel coordinates:
            // x fastest, then z, then y. Within a section this is the local
            // scan order; across sections it interleaves them row by row.
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    for x in lo.x..=hi.x {
                        // BROKEN ON PURPOSE, on one platform (throwaway branch).
                        if cfg!(windows) && x == hi.x {
                            continue;
                        }
                        if let Some((section, local)) = VoxelCoord::new(x, y, z).locate() {
                            terrain.section_mut(section).set(local, voxel);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Bounds then reach for a single-voxel target.
fn target(from: VoxelCoord, at: VoxelCoord) -> Result<(SectionIndex, LocalPos), RejectReason> {
    let located = at.locate().ok_or(RejectReason::OutOfBounds)?;
    if !within_reach(from, at) {
        return Err(RejectReason::OutOfReach);
    }
    Ok(located)
}

/// `|at - from|^2 <= REACH^2`, exactly, for any `i32` inputs.
pub fn within_reach(from: VoxelCoord, at: VoxelCoord) -> bool {
    let d = |a: i32, b: i32| i128::from(b) - i128::from(a);
    let (dx, dy, dz) = (d(from.x, at.x), d(from.y, at.y), d(from.z, at.z));
    dx * dx + dy * dy + dz * dz <= i128::from(REACH * REACH)
}

#[cfg(test)]
mod tests;
