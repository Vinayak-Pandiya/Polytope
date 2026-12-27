//! World fuzz: edit sequences and canonical-form transitions -- `PLAN.md` H3,
//! `VERIFICATION.md` sections 1.1 and 1.10.
//!
//! One seed is one run: an actor in one spot of the world, some tens of commands
//! a tick, everything a pure function of `(seed, ticks)`. Each run is checked
//! against a model that shares no code with the sim: a plain array of voxels per
//! section and the validation rules of `sim-core`'s `edit.rs`, written out again.
//!
//! * every tick: the rejections (index and reason) are exactly the model's, and
//!   exactly the sections with an accepted write are materialized;
//! * every [`CHECK_EVERY`] ticks: each edited section's canonical bytes equal a
//!   fresh write of the model's voxels;
//! * the last tick puts every generated voxel back: the voxel root must be that
//!   of a world nobody edited;
//! * at the end: a snapshot taken halfway, encoded, decoded and restored, then
//!   fed the remaining inputs, reproduces every per-tick root.
//!
//! The seed picks a style: few values, a count next to a palette bit-width
//! boundary, or a new value on every write (past 4,096, so the section goes
//! dense). The last quarter of a run writes two values and large boxes only, so
//! palettes shrink back. Boxes straddle `MAX_FILL_VOLUME`, some writes restore
//! the generated voxel, and some commands are out of reach or out of the world.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::collections::{BTreeMap, BTreeSet};

use polytope_sim_core::{
    CHUNK_EDGE, EntityId, InputCommand, MAX_FILL_VOLUME, MaterialId, REACH, RejectReason, Schedule,
    System, VoxelCoord, World, Y_MIN, advance_tick, apply_edits, encode_commands,
};
use polytope_store::Snapshot;
use polytope_voxel::{LocalPos, Representation, SECTION_VOLUME, Section, SectionIndex, Voxel};
use polytope_worldgen::ChunkDescriptor;

use crate::persist::{restore_snapshot, snapshot_world};
use crate::save_gate::{Digger, Rng};

/// Ticks between full comparisons with the model.
const CHECK_EVERY: u64 = 8;

const SCHEDULE: Schedule<Digger> = Schedule::new(&[apply_edits::<Digger> as System<Digger>]);

/// What a run covered, so a sweep that exercised nothing shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Coverage {
    pub accepted: u64,
    pub rejected: u64,
    /// Section comparisons by representation.
    pub uniform: u64,
    pub paletted: u64,
    pub dense: u64,
}

impl Coverage {
    pub fn add(&mut self, o: &Coverage) {
        self.accepted += o.accepted;
        self.rejected += o.rejected;
        self.uniform += o.uniform;
        self.paletted += o.paletted;
        self.dense += o.dense;
    }
}

/// The model: voxels by section and scan index, generated content read from a
/// world that is never edited.
struct Model {
    pristine: World<Digger>,
    generated: BTreeMap<u16, Vec<Voxel>>,
    sections: BTreeMap<u16, Vec<Voxel>>,
}

/// `(section bits, scan index)` of a voxel, or `None` outside the world.
fn place(at: VoxelCoord) -> Option<(u16, usize)> {
    let y = i64::from(at.y) - i64::from(Y_MIN);
    let axes = [i64::from(at.x), y, i64::from(at.z)];
    if axes.iter().any(|a| !(0..i64::from(CHUNK_EDGE)).contains(a)) {
        return None;
    }
    let [x, y, z] = axes.map(|a| a as usize);
    let section = SectionIndex::new((x / 32) as u8, (y / 32) as u8, (z / 32) as u8).ok()?;
    let local = LocalPos::new((x % 32) as u8, (y % 32) as u8, (z % 32) as u8).ok()?;
    Some((section.bits(), local.index()))
}

fn near(from: VoxelCoord, at: VoxelCoord) -> bool {
    let d = |a: i32, b: i32| (i128::from(a) - i128::from(b)).pow(2);
    d(from.x, at.x) + d(from.y, at.y) + d(from.z, at.z) <= i128::from(REACH).pow(2)
}

impl Model {
    fn generated(&mut self, section: u16) -> Result<&Vec<Voxel>, String> {
        if !self.generated.contains_key(&section) {
            let index = SectionIndex::from_bits(section).ok_or("section bits")?;
            let terrain = self.pristine.terrain().ok_or("no terrain")?;
            let s = Section::from_canonical(&terrain.section_canonical(index))
                .map_err(|e| format!("{e:?}"))?;
            let voxels = (0..SECTION_VOLUME)
                .filter_map(LocalPos::from_index)
                .map(|l| s.get(l))
                .collect();
            self.generated.insert(section, voxels);
        }
        self.generated
            .get(&section)
            .ok_or_else(|| "generated".into())
    }

    fn get(&mut self, (section, i): (u16, usize)) -> Result<Voxel, String> {
        if let Some(s) = self.sections.get(&section) {
            return Ok(s[i]);
        }
        Ok(self.generated(section)?[i])
    }

    fn set(&mut self, (section, i): (u16, usize), v: Voxel) -> Result<(), String> {
        if !self.sections.contains_key(&section) {
            let voxels = self.generated(section)?.clone();
            self.sections.insert(section, voxels);
        }
        if let Some(s) = self.sections.get_mut(&section) {
            s[i] = v;
        }
        Ok(())
    }

    /// Applies `c` from an actor at `from`; the inner error is the rejection.
    fn apply(
        &mut self,
        actor: EntityId,
        from: VoxelCoord,
        c: &InputCommand,
    ) -> Result<Result<(), RejectReason>, String> {
        use RejectReason as R;
        if c.actor() != actor {
            return Ok(Err(R::UnknownActor));
        }
        let voxel = |m, d| Voxel::new(m, d).map_err(|_| R::InvalidVoxel);
        let target = |at| {
            let p = place(at).ok_or(R::OutOfBounds)?;
            if near(from, at) {
                Ok(p)
            } else {
                Err(R::OutOfReach)
            }
        };
        let (at, v) = match *c {
            InputCommand::SetVoxel {
                at,
                material,
                density,
                ..
            } => match voxel(material, density).and_then(|v| Ok((target(at)?, v))) {
                Ok(w) => w,
                Err(r) => return Ok(Err(r)),
            },
            InputCommand::Mine { at, .. } => match target(at) {
                Ok(p) if self.get(p)?.material() == MaterialId::EMPTY => {
                    return Ok(Err(R::NothingToMine));
                }
                Ok(p) => (p, Voxel::EMPTY),
                Err(r) => return Ok(Err(r)),
            },
            InputCommand::Place { at, material, .. } => {
                if material == MaterialId::EMPTY {
                    return Ok(Err(R::InvalidVoxel));
                }
                match voxel(material, 255).and_then(|v| Ok((target(at)?, v))) {
                    Ok((p, _)) if self.get(p)?.material() != MaterialId::EMPTY => {
                        return Ok(Err(R::Occupied));
                    }
                    Ok(w) => w,
                    Err(r) => return Ok(Err(r)),
                }
            }
            InputCommand::FillBox {
                min,
                max,
                material,
                density,
                ..
            } => {
                let v = match voxel(material, density) {
                    Ok(v) => v,
                    Err(r) => return Ok(Err(r)),
                };
                if place(min).is_none() || place(max).is_none() {
                    return Ok(Err(R::OutOfBounds));
                }
                let axis = |a: i32, b: i32| a.min(b)..=a.max(b);
                let (xs, ys, zs) = (axis(min.x, max.x), axis(min.y, max.y), axis(min.z, max.z));
                let count = |r: &std::ops::RangeInclusive<i32>| (r.end() - r.start() + 1) as u64;
                if count(&xs) * count(&ys) * count(&zs) > MAX_FILL_VOLUME {
                    return Ok(Err(R::VolumeTooLarge));
                }
                let mut all = Vec::new();
                for x in xs {
                    for y in ys.clone() {
                        for z in zs.clone() {
                            all.push(VoxelCoord::new(x, y, z));
                        }
                    }
                }
                if all.iter().any(|&at| !near(from, at)) {
                    return Ok(Err(R::OutOfReach));
                }
                for at in all {
                    self.set(place(at).ok_or("box")?, v)?;
                }
                return Ok(Ok(()));
            }
            InputCommand::Move { .. } | InputCommand::ToggleFly { .. } => return Ok(Ok(())),
        };
        self.set(at, v)?;
        Ok(Ok(()))
    }

    /// Commands from `actor` putting back every voxel that is not the generated
    /// one, last first.
    fn undo(&self, actor: EntityId) -> Result<Vec<InputCommand>, String> {
        let mut out = Vec::new();
        for (&bits, voxels) in self.sections.iter().rev() {
            let index = SectionIndex::from_bits(bits).ok_or("section bits")?;
            let generated = self.generated.get(&bits).ok_or("generated")?;
            for (i, (now, was)) in voxels.iter().zip(generated).enumerate().rev() {
                if now != was {
                    let l = LocalPos::from_index(i).ok_or("scan index")?;
                    let axis = |section: u8, local: u8| 32 * i32::from(section) + i32::from(local);
                    out.push(InputCommand::SetVoxel {
                        actor,
                        at: VoxelCoord::new(
                            axis(index.x(), l.x()),
                            axis(index.y(), l.y()) + Y_MIN,
                            axis(index.z(), l.z()),
                        ),
                        material: was.material(),
                        density: was.density(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Exactly the sections with an accepted write are materialized.
    fn check_materialized(&self, world: &World<Digger>) -> Result<(), String> {
        let terrain = world.terrain().ok_or("no terrain")?;
        let have: BTreeSet<u16> = terrain
            .materialized_indices()
            .iter()
            .map(|i| i.bits())
            .collect();
        let want: BTreeSet<u16> = self.sections.keys().copied().collect();
        if have != want {
            return Err(format!("materialized sections {have:?}, expected {want:?}"));
        }
        Ok(())
    }

    /// Compares every edited section's content with `world`.
    fn check(&self, world: &World<Digger>, seen: &mut Coverage) -> Result<(), String> {
        let terrain = world.terrain().ok_or("no terrain")?;
        for (&bits, voxels) in &self.sections {
            let index = SectionIndex::from_bits(bits).ok_or("section bits")?;
            let mut fresh =
                Section::from_voxels(voxels.clone().into_boxed_slice()).ok_or("volume")?;
            if terrain.section_canonical(index) != fresh.canonical() {
                return Err(format!(
                    "section ({}, {}, {}): canonical bytes differ from a fresh write of the same voxels",
                    index.x(),
                    index.y(),
                    index.z()
                ));
            }
            *match fresh.representation() {
                Representation::Uniform => &mut seen.uniform,
                Representation::Paletted => &mut seen.paletted,
                Representation::Dense => &mut seen.dense,
            } += 1;
        }
        Ok(())
    }
}

/// The `k`th distinct voxel value; 0 is empty.
fn value(k: u64) -> (MaterialId, u8) {
    if k == 0 {
        (MaterialId::EMPTY, 0)
    } else {
        (MaterialId(1 + (k / 255) as u16), 1 + (k % 255) as u8)
    }
}

/// Distinct-value counts either side of a palette bit-width step.
const BOUNDARIES: [u64; 10] = [2, 3, 4, 5, 8, 9, 16, 17, 256, 257];

struct Script {
    rng: Rng,
    actor: EntityId,
    at: VoxelCoord,
    /// Target offsets from the actor are `-half..half` per axis.
    half: i32,
    /// `None`: a new value every time.
    values: Option<u64>,
    fresh_value: u64,
}

impl Script {
    fn new(seed: u64, actor: EntityId) -> Self {
        let mut rng = Rng::new(seed);
        let s = |rng: &mut Rng, lo: u64, n: u64| (32 * (lo + rng.below(n))) as i32;
        let values = match rng.below(3) {
            0 => Some(3),
            1 => Some(BOUNDARIES[rng.below(BOUNDARIES.len() as u64) as usize]),
            _ => None,
        };
        // The middle of a section (almost all of it in reach), or a corner
        // shared by eight; one run in eight sits in the corner of the world.
        // Going dense takes one section getting all the writes.
        let middle = values.is_none() || rng.below(2) == 0;
        let half = if middle { 16 } else { 20 };
        let at = if values.is_some() && rng.below(8) == 0 {
            VoxelCoord::new(0, Y_MIN, 0)
        } else {
            let off = if middle { 16 } else { 0 };
            VoxelCoord::new(
                s(&mut rng, 1, 30) + off,
                s(&mut rng, 8, 16) + Y_MIN + off,
                s(&mut rng, 1, 30) + off,
            )
        };
        Self {
            rng,
            actor,
            at,
            half,
            values,
            fresh_value: 0,
        }
    }

    fn target(&mut self) -> VoxelCoord {
        let (h, n) = (self.half, 2 * self.half as u64);
        let mut o = || self.rng.below(n) as i32 - h;
        let (x, y, z) = (o(), o(), o());
        VoxelCoord::new(self.at.x + x, self.at.y + y, self.at.z + z)
    }

    fn tick(&mut self, model: &mut Model, shrink: bool) -> Result<Vec<InputCommand>, String> {
        let n = if self.values.is_none() {
            96
        } else {
            self.rng.below(24)
        };
        (0..n).map(|_| self.command(model, shrink)).collect()
    }

    fn command(&mut self, model: &mut Model, shrink: bool) -> Result<InputCommand, String> {
        let actor = self.actor;
        let at = self.target();
        let (material, density) = match self.values {
            _ if shrink => value(self.rng.below(2)),
            Some(n) => value(self.rng.below(n)),
            None => {
                self.fresh_value += 1;
                value(self.fresh_value)
            }
        };
        let set = InputCommand::SetVoxel {
            actor,
            at,
            material,
            density,
        };
        // Boxes would wipe out a run that is collecting distinct values.
        let boxes = shrink || self.values.is_some();
        Ok(match self.rng.below(32) {
            0..=2 => InputCommand::Mine { actor, at },
            3..=4 => InputCommand::Place {
                actor,
                at,
                material,
            },
            // Put the generated voxel back.
            5..=8 => match place(at) {
                Some((section, i)) => {
                    let v = model.generated(section)?[i];
                    InputCommand::SetVoxel {
                        actor,
                        at,
                        material: v.material(),
                        density: v.density(),
                    }
                }
                None => set,
            },
            9..=11 if boxes => {
                // 16 x 16 x 15..=17: below, at and above the maximum volume.
                let big = self.rng.below(2) == 0;
                let mut side = |n: u64| self.rng.below(n) as i32;
                let (dx, dy, dz) = if big {
                    (15, 15, 14 + side(3))
                } else {
                    (side(6), side(6), side(6))
                };
                // Towards the actor, so most boxes are wholly in reach.
                let to = |a: i32, c: i32, d: i32| if a < c { a + d } else { a - d };
                InputCommand::FillBox {
                    actor,
                    min: at,
                    max: VoxelCoord::new(
                        to(at.x, self.at.x, dx),
                        to(at.y, self.at.y, dy),
                        to(at.z, self.at.z, dz),
                    ),
                    material,
                    density,
                }
            }
            // Never valid: a far target, extreme coordinates, a bad voxel, a
            // dead actor.
            12 => match self.rng.below(4) {
                0 => InputCommand::Mine {
                    actor,
                    at: VoxelCoord::new(at.x + 26 + self.half, at.y, at.z),
                },
                1 => InputCommand::FillBox {
                    actor,
                    min: VoxelCoord::new(i32::MIN, i32::MIN, i32::MIN),
                    max: VoxelCoord::new(i32::MAX, i32::MAX, i32::MAX),
                    material,
                    density,
                },
                2 => InputCommand::SetVoxel {
                    actor,
                    at,
                    material: MaterialId::EMPTY,
                    density: 1,
                },
                _ => InputCommand::Mine {
                    actor: EntityId::from_bits(actor.to_bits() + 1),
                    at,
                },
            },
            _ => set,
        })
    }
}

/// Runs `seed` for `ticks` ticks on worlds from `fresh` (terrain, no entities,
/// tick 0), which `descriptor` describes. An error says what went wrong first.
pub fn run(
    fresh: &dyn Fn() -> World<Digger>,
    descriptor: &ChunkDescriptor,
    seed: u64,
    ticks: u64,
) -> Result<Coverage, String> {
    let mut world = fresh();
    let mut script = Script::new(seed, EntityId::from_bits(0));
    script.actor = world.spawn(Digger::at(script.at));
    let mut model = Model {
        pristine: fresh(),
        generated: BTreeMap::new(),
        sections: BTreeMap::new(),
    };
    let mut seen = Coverage::default();
    let mut half: Option<Vec<u8>> = None;
    let mut after = Vec::new();
    for t in 0..ticks {
        if t == ticks / 2 {
            let snap = snapshot_world(&world, descriptor).map_err(|e| format!("{e:?}"))?;
            half = Some(snap.encode());
        }
        let last = t + 1 == ticks;
        let commands = if last {
            model.undo(script.actor)?
        } else {
            script.tick(&mut model, t >= ticks - ticks / 4)?
        };
        let mut want = Vec::new();
        for (i, c) in commands.iter().enumerate() {
            match model.apply(script.actor, script.at, c)? {
                Ok(()) => seen.accepted += 1,
                Err(reason) => want.push((i as u32, reason)),
            }
        }
        seen.rejected += want.len() as u64;
        let input = encode_commands(&commands);
        let root = advance_tick(&mut world, SCHEDULE, &input);
        let got: Vec<_> = world
            .rejections()
            .iter()
            .map(|r| (r.index, r.reason))
            .collect();
        if got != want {
            return Err(format!("tick {t}: rejections {got:?}, expected {want:?}"));
        }
        model
            .check_materialized(&world)
            .map_err(|e| format!("tick {t}: {e}"))?;
        if t % CHECK_EVERY == CHECK_EVERY - 1 || last {
            model
                .check(&world, &mut seen)
                .map_err(|e| format!("tick {t}: {e}"))?;
        }
        if last {
            let voxels = |w: &World<Digger>| w.terrain().map(|t| t.voxel_root());
            if voxels(&world) != voxels(&model.pristine) {
                return Err("every edit undone, but the voxel root is not the unedited one".into());
            }
        }
        if half.is_some() {
            after.push((t, input, root));
        }
    }
    if let Some(bytes) = half {
        let snap = Snapshot::decode(&bytes).map_err(|e| format!("snapshot: {e:?}"))?;
        let mut loaded = fresh();
        restore_snapshot(&mut loaded, descriptor, &snap).map_err(|e| format!("restore: {e:?}"))?;
        for (t, input, root) in after {
            if advance_tick(&mut loaded, SCHEDULE, &input) != root {
                return Err(format!("tick {t}: the loaded world's root differs"));
            }
        }
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_sim_core::{EmptySections, Hash, SectionSource};
    use polytope_voxel::section_leaf_hash;
    use polytope_worldgen::layout::initial_chunk;
    use std::cell::Cell;

    fn empty() -> World<Digger> {
        World::with_terrain(1, Box::new(EmptySections::new()))
    }

    /// Committed seeds, over empty terrain (the nightly sweep runs on worldgen
    /// terrain): clean, and between them every representation is compared.
    #[test]
    fn committed_seeds_are_clean_and_reach_every_representation() {
        let d = initial_chunk(1, 0).unwrap();
        let mut all = Coverage::default();
        for seed in 0..12 {
            let seen = run(&empty, &d, seed, 128).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            all.add(&seen);
        }
        assert!(all.accepted > 1000 && all.rejected > 100, "{all:?}");
        assert!(
            all.uniform > 0 && all.paletted > 0 && all.dense > 0,
            "{all:?}"
        );
    }

    #[derive(Debug)]
    struct Stone(Hash);

    impl SectionSource for Stone {
        fn generate(&self, _: SectionIndex) -> Section {
            Section::uniform(Voxel::new(MaterialId(1), 255).unwrap())
        }
        fn default_leaf(&self, _: SectionIndex) -> Hash {
            self.0
        }
    }

    /// The check can fail: the edited world (made first) stands on stone while
    /// the model's stands on air.
    #[test]
    fn a_world_that_differs_from_the_model_is_found() {
        let d = initial_chunk(1, 0).unwrap();
        let made = Cell::new(0);
        let fresh = || {
            made.set(made.get() + 1);
            if made.get() > 1 {
                return empty();
            }
            let leaf = section_leaf_hash(
                Section::uniform(Voxel::new(MaterialId(1), 255).unwrap()).canonical(),
            );
            World::with_terrain(1, Box::new(Stone(leaf)))
        };
        assert!(run(&fresh, &d, 0, 32).is_err());
    }
}
