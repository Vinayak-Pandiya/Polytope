//! The simulation -- PLAN.md E1, compiled once and instantiated twice.
//!
//! 512 bodies in a square box, constant gravity, elastic collisions against the
//! walls and against each other, a fixed solver iteration count, and a pair
//! ordering that is a pure function of the sorted entity order.
//!
//! It is a fixture, not a physics engine (`SPEC.md` section 3). There is no
//! broadphase, no sleeping, no continuous collision detection and no positional
//! correction, because none of those change what the replay gate measures and
//! every one of them is another place for the two variants to differ for a
//! reason that is not numeric.
//!
//! # No square root anywhere
//!
//! `SPEC.md` section 4.6 asks for squared-magnitude comparison to be the idiom,
//! because square root is expensive to arithmetize at M8. Taken seriously, it
//! removes square root from this simulation completely:
//!
//! - the contact test compares `|d|^2` against `(r_a + r_b)^2`;
//! - the approach test is the sign of `dv . d`, which needs no normalisation;
//! - the elastic impulse is `d * (dv . d) / |d|^2`, which is the usual
//!   `(dv . n) n` with the two `1/|d|` factors folded into one division.
//!
//! So the fixture calls no transcendental at all -- not `sqrt`, not `sin`. That
//! is the correct outcome rather than a gap in coverage: `polytope-fixed`'s and
//! `polytope-f64`'s transcendentals have their own golden tests against
//! arbitrary-precision references, which is stronger evidence than a bouncing
//! body would provide, and inventing a use for them here would be inventing
//! physics the fixture does not need.
//!
//! # Why the pair loop copies the bodies out
//!
//! `World` hands out one `&mut` at a time, by design -- it is a sorted vector,
//! not an arena of cells. Resolving a pair needs two. Lifting the bodies into a
//! local buffer, solving there, and writing back in the same sorted order costs
//! one 512-element copy per tick and keeps `World`'s API from having to grow a
//! two-at-once accessor that only this fixture would ever use.
//!
//! # Determinism of the pair ordering
//!
//! `i` ascends over the sorted-ID iteration and `j` ascends from `i + 1`, so the
//! sequence of pair resolutions is fixed by the entity set alone. Collision
//! response is order-dependent -- resolving `(a, b)` before `(a, c)` gives a
//! different answer than the reverse -- so this ordering is protocol, exactly
//! like the field indices in `body.rs`.

use polytope_sim_core::{Purpose, Schedule, System, TICK_HZ, TickInput, World};

use crate::body::Body;
use crate::input::{self, Event, IMPULSE_SCALE};
use crate::scalar::{Scalar, Vec2};

// ---------------------------------------------------------------------------
// Parameters. Integers, shared by both variants.
//
// Every one of these is turned into a scalar by `Scalar::ratio`, so the two
// variants derive their constants from the same pair of integers rather than
// from two separately written literals. A mistyped constant in one variant would
// otherwise be indistinguishable from a numeric divergence.
// ---------------------------------------------------------------------------

/// PLAN.md E1: 512 bodies.
pub const BODY_COUNT: u32 = 512;

/// The box is `[-BOX_HALF, BOX_HALF]` on both axes.
pub const BOX_HALF: i32 = 128;

/// Constant downward acceleration, `-9.81` per second squared.
pub const GRAVITY_NUM: i32 = -981;
pub const GRAVITY_DEN: i32 = 100;

/// Per-axis speed cap.
///
/// This is what turns "runs without saturation events" from a hope into a
/// property. It is also the fixture's stand-in for the movement bound M8
/// verifies (`PROJECT.md` section 2.4): a body's displacement in one tick is
/// bounded by `MAX_SPEED / TICK_HZ`, which `tests.rs` checks directly, by
/// comparing squares rather than distances.
pub const MAX_SPEED: i32 = 64;

/// Passes of the pairwise solver per tick. Fixed at compile time -- never a
/// convergence test, for the same reason transcendentals never use one.
pub const SOLVER_ITERATIONS: usize = 2;

/// Broadphase cell edge, in world units.
///
/// Must exceed the greatest possible contact distance, which is twice the
/// greatest radius [`radius_from`] can return -- just under 1.5. At 4 units the
/// margin is wide, the grid is 64x64, and a 3x3 neighbourhood is provably
/// sufficient. `cell_size_covers_every_contact` in `tests.rs` fails if
/// `radius_from` is ever widened past this.
pub const CELL_SIZE: i32 = 4;

/// Cells per axis. `2 * BOX_HALF / CELL_SIZE`.
const GRID_DIM: usize = (2 * BOX_HALF / CELL_SIZE) as usize;
const GRID_CELLS: usize = GRID_DIM * GRID_DIM;

/// Bodies are laid out on a `LATTICE_COLS x LATTICE_ROWS` grid.
/// `32 * 16 == BODY_COUNT`.
const LATTICE_COLS: i32 = 32;
const LATTICE_ROWS: i32 = 16;

/// Denominator for a roll reduced to `[-1, 1)`.
const FRACTION_DEN: i32 = 1 << 15;

/// How far a body may sit from its lattice point, as `JITTER / FRACTION_DEN`
/// of a unit. Small enough that no two bodies start in contact.
const JITTER: i32 = FRACTION_DEN * 3 / 4;

/// Initial speed range, per axis.
const INITIAL_SPEED: i32 = 12;

/// Below this squared separation a pair is skipped.
///
/// The impulse divides by `|d|^2`, so a near-coincident pair would produce an
/// enormous velocity. The speed cap would contain it, but the pair would still
/// have exchanged a meaningless impulse; skipping is both cheaper and easier to
/// reason about. Bodies start at least 8 units apart, so this is a guard against
/// the degenerate case rather than something the run is expected to reach.
const MIN_SEPARATION_NUM: i32 = 1;
const MIN_SEPARATION_DEN: i32 = 256;

// ---------------------------------------------------------------------------
// Purposes. One per call site, each carrying its provability class.
// ---------------------------------------------------------------------------

/// Lattice jitter. Bulk: nothing will ever be asked to prove where a body
/// started.
const PLACEMENT: Purpose = Purpose::bulk(0x504C_4143);
/// Initial velocity. Bulk, and a separate tag so it cannot collide with
/// `PLACEMENT` on the same entity in the same tick (`SPEC.md` section 4.4).
const LAUNCH: Purpose = Purpose::bulk(0x4C41_554E);
/// Initial radius. Bulk.
const SIZING: Purpose = Purpose::bulk(0x5349_5A45);
/// The radius of a body created by a `Spawn` event.
///
/// **Provable**, and the only provable roll in the fixture. A spawn is resolved
/// mid-tick from the input log, which is the shape of the things `SPEC.md`
/// section 4.4 assigns to that class -- drop tables and craft resolution -- so
/// it is also the one roll here that an M8 circuit would have to reproduce.
/// Grep for `Purpose::provable` and this is what turns up, which is the property
/// the split exists to provide.
const SPAWN_RADIUS: Purpose = Purpose::provable(0x5350_574E);

// ---------------------------------------------------------------------------
// Derived scalars.
// ---------------------------------------------------------------------------

/// Seconds per tick. `1 / 30` is not exact in either variant, and it does not
/// need to be: each rounds the same rational its own way, and the gate compares
/// a variant against itself on another platform, never against the other
/// variant.
fn dt<S: Scalar>() -> S {
    S::ratio(1, TICK_HZ as i32)
}

fn gravity<S: Scalar>() -> Vec2<S> {
    Vec2::new(S::ZERO, S::ratio(GRAVITY_NUM, GRAVITY_DEN))
}

/// A roll reduced to a rational in `[-1, 1)` with denominator `FRACTION_DEN`.
///
/// The top 16 bits, recentred. Integers in, integers out: each variant converts
/// the same numerator its own way, so the randomness cannot be a source of
/// difference between them.
fn signed_fraction(roll: u64) -> i32 {
    ((roll >> 48) as i32) - FRACTION_DEN
}

// ---------------------------------------------------------------------------
// World construction.
// ---------------------------------------------------------------------------

/// Builds the initial world: `count` bodies on a lattice, jittered and launched
/// from the world seed.
///
/// Reproducible from `seed` alone. The rolls are keyed by the entity's real ID,
/// which the allocator assigns deterministically, so replaying a recording
/// rebuilds exactly this world (`PROJECT.md` section 2.3).
pub fn build_world<S: Scalar>(seed: u64, count: u32) -> World<Body<S>> {
    let mut world = World::new(seed);
    let placeholder = Body::new(Vec2::zero(), Vec2::zero(), S::ZERO);

    for index in 0..count as i32 {
        let id = world.spawn(placeholder);
        let roller = world.roller();

        let col = index % LATTICE_COLS;
        let row = index / LATTICE_COLS;
        // Cell centres: the box is 2 * BOX_HALF wide, so a cell is
        // 2 * BOX_HALF / COLS across and the first centre sits half a cell in.
        let cell_w = 2 * BOX_HALF / LATTICE_COLS;
        let cell_h = 2 * BOX_HALF / LATTICE_ROWS;
        let base_x = -BOX_HALF + cell_w / 2 + col * cell_w;
        let base_y = -BOX_HALF + cell_h / 2 + row * cell_h;

        let jitter = roller.roll(id, PLACEMENT);
        let launch = roller.roll(id, LAUNCH);
        let sizing = roller.roll(id, SIZING);

        let position = Vec2::new(
            S::from_int(base_x)
                + S::ratio(
                    signed_fraction(jitter) * JITTER / FRACTION_DEN,
                    FRACTION_DEN,
                ),
            S::from_int(base_y)
                + S::ratio(
                    signed_fraction(jitter >> 16) * JITTER / FRACTION_DEN,
                    FRACTION_DEN,
                ),
        );
        let velocity = Vec2::new(
            S::ratio(signed_fraction(launch) * INITIAL_SPEED, FRACTION_DEN),
            S::ratio(signed_fraction(launch >> 16) * INITIAL_SPEED, FRACTION_DEN),
        );

        if let Some(body) = world.get_mut(id) {
            *body = Body::new(position, velocity, radius_from(sizing));
        }
    }
    world
}

/// Radius in `[0.5, 0.75)`, from the low bits of a roll. A power-of-two
/// denominator, so both variants represent it exactly.
pub(crate) fn radius_from<S: Scalar>(roll: u64) -> S {
    S::ratio(2048 + (roll & 0x3FF) as i32, 4096)
}

// ---------------------------------------------------------------------------
// Systems, in declared static order.
// ---------------------------------------------------------------------------

/// Applies this tick's log entry.
pub fn apply_input<S: Scalar>(world: &mut World<Body<S>>, input: &TickInput) {
    for event in input::decode(input) {
        match event {
            Event::Impulse { entity, dx, dy } => {
                let delta = Vec2::new(S::ratio(dx, IMPULSE_SCALE), S::ratio(dy, IMPULSE_SCALE));
                if let Some(body) = world.get_mut(entity) {
                    body.velocity = body.velocity + delta;
                }
            }
            Event::Spawn { x, y, vx, vy } => {
                let position = Vec2::new(
                    S::ratio(x, IMPULSE_SCALE)
                        .clamp_to(S::from_int(-BOX_HALF), S::from_int(BOX_HALF)),
                    S::ratio(y, IMPULSE_SCALE)
                        .clamp_to(S::from_int(-BOX_HALF), S::from_int(BOX_HALF)),
                );
                let velocity = Vec2::new(S::ratio(vx, IMPULSE_SCALE), S::ratio(vy, IMPULSE_SCALE));
                // Spawn first, then roll: the provable roll is keyed by the real
                // entity ID, which is what an M8 circuit would witness.
                let id = world.spawn(Body::new(position, velocity, S::ONE));
                let sizing = world.roller().roll(id, SPAWN_RADIUS);
                if let Some(body) = world.get_mut(id) {
                    body.radius = radius_from(sizing);
                }
            }
            Event::Despawn { entity } => {
                world.despawn(entity);
            }
        }
    }
}

/// Gravity, the speed cap, then position.
pub fn integrate<S: Scalar>(world: &mut World<Body<S>>, _input: &TickInput) {
    let step = dt::<S>();
    let acceleration = gravity::<S>().scale(step);
    let cap = S::from_int(MAX_SPEED);

    for (_, body) in world.iter_mut() {
        let velocity = body.velocity + acceleration;
        // Per-axis, so no square root is needed to enforce it. A magnitude cap
        // would need one, and `SPEC.md` section 4.6 is explicit that the square
        // root is the thing to avoid.
        body.velocity = Vec2::new(
            velocity.x.clamp_to(-cap, cap),
            velocity.y.clamp_to(-cap, cap),
        );
        body.position = body.position + body.velocity.scale(step);
    }
}

/// Elastic pairwise collisions, `SOLVER_ITERATIONS` passes.
///
/// Candidate pairs come from a uniform grid rather than from every pair of
/// bodies. That is not an optimisation added for its own sake: the naive form
/// measured 411 ticks/second at 512 bodies against `SPEC.md` section 9's floor
/// of 1000, and it made the 10,000-tick acceptance run take minutes in a debug
/// build, which is where CI runs half its jobs.
///
/// The grid is **exact, not approximate**. [`CELL_SIZE`] is larger than the
/// greatest possible contact distance, so two bodies that touch are always
/// within one cell of each other and the 3x3 neighbourhood cannot miss a pair
/// the naive loop would have found. `cell_size_covers_every_contact` in
/// `tests.rs` pins that relationship, and `grid_finds_every_naive_pair` checks
/// the two agree on a real world rather than trusting the argument.
pub fn collide_pairs<S: Scalar>(world: &mut World<Body<S>>, _input: &TickInput) {
    let mut bodies: Vec<Body<S>> = world.iter().map(|(_, body)| *body).collect();

    // Positions do not change inside this system -- only velocities do -- so
    // the grid is built once and reused across the solver passes.
    let grid = Grid::build(&bodies);
    for _ in 0..SOLVER_ITERATIONS {
        grid.for_each_pair(bodies.len(), |i, j| resolve_pair(&mut bodies, i, j));
    }

    // Same sorted order on the way back in: `iter_mut` walks the same vector
    // `iter` did, and nothing spawned or despawned in between.
    for ((_, slot), solved) in world.iter_mut().zip(bodies) {
        *slot = solved;
    }
}

/// A uniform grid over the box, built by counting sort.
///
/// A counting sort rather than a vector per cell: it is two integer passes over
/// contiguous memory, it allocates twice regardless of how the bodies are
/// distributed, and -- the part that matters here -- it leaves each cell's
/// occupants in ascending body index, which is what makes the pair order
/// canonical.
///
/// No `HashMap`, which is both a lint rule and the right call: `SPEC.md`
/// section 8 bans hash containers in sim crates because their iteration order
/// is not canonical, and a spatial hash keyed by cell would have put exactly
/// that order in the middle of a collision solver.
pub(crate) struct Grid {
    /// `starts[c]..starts[c + 1]` indexes [`Grid::order`] for cell `c`.
    starts: Vec<u32>,
    /// Body indices, grouped by cell, ascending within each cell.
    order: Vec<u32>,
    /// Cell of each body, indexed by body index.
    cell_of: Vec<u32>,
}

impl Grid {
    pub(crate) fn build<S: Scalar>(bodies: &[Body<S>]) -> Grid {
        let cell_of: Vec<u32> = bodies.iter().map(|body| cell_index(body)).collect();

        let mut starts = vec![0u32; GRID_CELLS + 1];
        for &cell in &cell_of {
            starts[cell as usize + 1] += 1;
        }
        for c in 1..=GRID_CELLS {
            starts[c] += starts[c - 1];
        }

        let mut cursor = starts.clone();
        let mut order = vec![0u32; bodies.len()];
        for (index, &cell) in cell_of.iter().enumerate() {
            let slot = &mut cursor[cell as usize];
            order[*slot as usize] = index as u32;
            *slot += 1;
        }

        Grid {
            starts,
            order,
            cell_of,
        }
    }

    /// Every candidate pair, exactly once, in canonical order.
    ///
    /// `i` ascends over the sorted-ID iteration; for each `i` the nine
    /// neighbouring cells are visited in a fixed `(dy, dx)` order; within a cell
    /// the occupants ascend. The `j > i` test is what keeps each pair to one
    /// visit, and it also means the pair is always resolved with the
    /// lower-indexed body as `a` -- the impulse is antisymmetric, so which body
    /// is `a` changes the rounding.
    pub(crate) fn for_each_pair(&self, count: usize, mut resolve: impl FnMut(usize, usize)) {
        for i in 0..count {
            let cell = self.cell_of[i];
            let (cx, cy) = (
                (cell % GRID_DIM as u32) as i32,
                (cell / GRID_DIM as u32) as i32,
            );
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (cx + dx, cy + dy);
                    if nx < 0 || ny < 0 || nx >= GRID_DIM as i32 || ny >= GRID_DIM as i32 {
                        continue;
                    }
                    let neighbour = (ny as usize) * GRID_DIM + nx as usize;
                    let (from, to) = (
                        self.starts[neighbour] as usize,
                        self.starts[neighbour + 1] as usize,
                    );
                    for &j in &self.order[from..to] {
                        if j as usize > i {
                            resolve(i, j as usize);
                        }
                    }
                }
            }
        }
    }
}

/// Which cell a body's centre falls in.
///
/// The coordinate is shifted into `[0, 2 * BOX_HALF]` and clamped *before* the
/// integer conversion, which is what lets [`Scalar::floor_to_int`] have a
/// non-negative precondition: `Fx` floors and `f64` truncates, and on
/// non-negative input those are the same operation. The final clamp covers a
/// body sitting exactly on the far wall, which would otherwise index one cell
/// past the end.
fn cell_index<S: Scalar>(body: &Body<S>) -> u32 {
    let span = S::from_int(2 * BOX_HALF);
    let cell = S::from_int(CELL_SIZE);
    let shift = S::from_int(BOX_HALF);

    let x = (body.position.x + shift).clamp_to(S::ZERO, span);
    let y = (body.position.y + shift).clamp_to(S::ZERO, span);
    let cx = (x / cell).floor_to_int().clamp(0, GRID_DIM as i32 - 1);
    let cy = (y / cell).floor_to_int().clamp(0, GRID_DIM as i32 - 1);
    (cy as u32) * GRID_DIM as u32 + cx as u32
}

/// One equal-mass elastic exchange along the line of centres.
///
/// Skipped unless the pair is both overlapping and approaching. The approach
/// test is what keeps a resting overlap from being resolved twice and pumping
/// energy into the system, and it is why `SOLVER_ITERATIONS` passes converge
/// rather than oscillate.
fn resolve_pair<S: Scalar>(bodies: &mut [Body<S>], i: usize, j: usize) {
    let a = bodies[i];
    let b = bodies[j];

    let offset = b.position - a.position;
    let separation_squared = offset.length_squared();
    let contact = a.radius + b.radius;
    if separation_squared >= contact * contact {
        return;
    }
    if separation_squared <= S::ratio(MIN_SEPARATION_NUM, MIN_SEPARATION_DEN) {
        return;
    }

    let relative = b.velocity - a.velocity;
    let approach = relative.dot(offset);
    if approach >= S::ZERO {
        return; // separating, or moving along the contact plane
    }

    // (dv . n) n with n = offset / |offset|, both factors of 1/|offset| folded
    // into the single division -- so no square root (`SPEC.md` section 4.6).
    // Equal masses, restitution 1: the pair exchanges the component of its
    // relative velocity along the line of centres, which conserves kinetic
    // energy exactly in real arithmetic.
    let impulse = offset.scale(approach / separation_squared);
    bodies[i].velocity = a.velocity + impulse;
    bodies[j].velocity = b.velocity - impulse;
}

/// Elastic reflection off the AABB walls.
///
/// Runs last, so a body is inside the box at the moment the state root is taken.
/// That makes the position invariant in `tests.rs` exact rather than approximate.
pub fn collide_walls<S: Scalar>(world: &mut World<Body<S>>, _input: &TickInput) {
    let half = S::from_int(BOX_HALF);

    for (_, body) in world.iter_mut() {
        let limit = half - body.radius;
        let (position, velocity) = (body.position, body.velocity);
        let (px, vx) = reflect(position.x, velocity.x, limit);
        let (py, vy) = reflect(position.y, velocity.y, limit);
        body.position = Vec2::new(px, py);
        body.velocity = Vec2::new(vx, vy);
    }
}

/// One axis against `[-limit, limit]`.
///
/// The velocity is only reversed if it points *into* the wall. Reflecting
/// unconditionally would trap a body that is already leaving, flipping it back
/// every tick.
fn reflect<S: Scalar>(position: S, velocity: S, limit: S) -> (S, S) {
    if position < -limit {
        return (
            -limit,
            if velocity < S::ZERO {
                -velocity
            } else {
                velocity
            },
        );
    }
    if position > limit {
        return (
            limit,
            if velocity > S::ZERO {
                -velocity
            } else {
                velocity
            },
        );
    }
    (position, velocity)
}

/// The declared static order (`SPEC.md` section 6).
///
/// Input first, so an impulse takes effect on the tick it is logged for.
/// Walls last, so the state root always describes bodies inside the box.
///
/// One list, shared by both variants -- the ordering is part of what E1b holds
/// constant while the numeric type changes, so two per-variant lists that could
/// drift apart would defeat the comparison.
pub fn schedule<S: Scalar>() -> Schedule<Body<S>> {
    const fn systems<S: Scalar>() -> &'static [System<Body<S>>] {
        &[
            apply_input::<S>,
            integrate::<S>,
            collide_pairs::<S>,
            collide_walls::<S>,
        ]
    }
    Schedule::new(systems::<S>())
}
