//! The per-tick input log -- PLAN.md D3 and E1.
//!
//! # Why the fixture has inputs at all
//!
//! A replay harness driven by empty inputs tests the tick loop and nothing else:
//! the run is a pure function of the seed, so the recording could be thrown away
//! and the hash stream would still reproduce. The input log is the part of D4
//! that would go untested, and it is also the part most likely to break, because
//! it is the one thing crossing the boundary between a file and the simulation.
//!
//! So the fixture takes real events. Three of them, chosen because each
//! exercises something the harness promises:
//!
//! - [`Event::Impulse`] perturbs a body, so the stream depends on the log and
//!   not only on the seed.
//! - [`Event::Spawn`] and [`Event::Despawn`] change the entity count, which
//!   changes the *shape* of the Merkle tree -- exercising the odd-node carry-up
//!   in `SPEC.md` section 5 and the stable-ID reuse rules in PLAN.md D1, neither
//!   of which a fixed population reaches.
//!
//! # Entities are named by ID, not by position
//!
//! An event names an `EntityId`, never an ordinal into the sorted iteration.
//! IDs are reproducible from the log alone (`PROJECT.md` section 2.3), so a
//! recording that names them stays correct when the population changes, whereas
//! an ordinal silently retargets to a different body the moment anything spawns.
//!
//! # Decoding is total
//!
//! A log is a file, so it is untrusted input. Every malformed byte sequence has
//! a defined, deterministic outcome -- decoding stops at the first event that
//! does not fit, and an unknown tag ends the stream rather than being skipped by
//! a guessed length. Nothing here panics, and two platforms handed the same
//! corrupt bytes drop exactly the same events.

use polytope_sim_core::{EntityId, TickInput};

/// Fixed-point denominator for the values an event carries.
///
/// A power of two, so `k / IMPULSE_SCALE` is exact in both variants and the
/// event decodes to the same number in each. A decimal denominator would round
/// differently in `Fx` than in `f64` and show up as a numeric divergence that
/// was really an encoding choice.
pub const IMPULSE_SCALE: i32 = 1024;

const TAG_IMPULSE: u8 = 0x01;
const TAG_SPAWN: u8 = 0x02;
const TAG_DESPAWN: u8 = 0x03;

const LEN_IMPULSE: usize = 1 + 8 + 4 + 4;
const LEN_SPAWN: usize = 1 + 4 + 4 + 4 + 4;
const LEN_DESPAWN: usize = 1 + 8;

/// One thing that happens on one tick.
///
/// Velocities and positions travel as `i32` counts of `1 / IMPULSE_SCALE`, so
/// the wire format carries no float and no fixed-point representation -- it is
/// integers, and each variant turns them into its own numeric type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Add `(dx, dy) / IMPULSE_SCALE` to one body's velocity.
    Impulse { entity: EntityId, dx: i32, dy: i32 },
    /// Add a body at `(x, y) / IMPULSE_SCALE` with velocity
    /// `(vx, vy) / IMPULSE_SCALE` and the default radius.
    Spawn { x: i32, y: i32, vx: i32, vy: i32 },
    /// Remove a body. A stale or unknown ID is a no-op, not an error: the log is
    /// authoritative about what was *requested*, and the world is authoritative
    /// about what exists.
    Despawn { entity: EntityId },
}

impl Event {
    fn encode(self, out: &mut Vec<u8>) {
        match self {
            Event::Impulse { entity, dx, dy } => {
                out.push(TAG_IMPULSE);
                out.extend_from_slice(&entity.to_bits().to_le_bytes());
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
            Event::Spawn { x, y, vx, vy } => {
                out.push(TAG_SPAWN);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
                out.extend_from_slice(&vx.to_le_bytes());
                out.extend_from_slice(&vy.to_le_bytes());
            }
            Event::Despawn { entity } => {
                out.push(TAG_DESPAWN);
                out.extend_from_slice(&entity.to_bits().to_le_bytes());
            }
        }
    }
}

/// Packs events into one tick's [`TickInput`].
pub fn encode(events: &[Event]) -> TickInput {
    let mut bytes = Vec::new();
    for event in events {
        event.encode(&mut bytes);
    }
    TickInput::new(bytes)
}

/// Reads events back, stopping at the first byte sequence that does not decode.
///
/// Truncation and unknown tags both end the stream. Neither is reported: a
/// decoder that returned an error would put the tick loop in the position of
/// deciding what to do about it mid-tick, and the only safe answer -- apply the
/// prefix that did decode -- is what this does directly.
pub fn decode(input: &TickInput) -> Vec<Event> {
    let bytes = input.bytes();
    let mut events = Vec::new();
    let mut at = 0usize;

    while at < bytes.len() {
        match bytes[at] {
            TAG_IMPULSE if at + LEN_IMPULSE <= bytes.len() => {
                events.push(Event::Impulse {
                    entity: EntityId::from_bits(u64_at(bytes, at + 1)),
                    dx: i32_at(bytes, at + 9),
                    dy: i32_at(bytes, at + 13),
                });
                at += LEN_IMPULSE;
            }
            TAG_SPAWN if at + LEN_SPAWN <= bytes.len() => {
                events.push(Event::Spawn {
                    x: i32_at(bytes, at + 1),
                    y: i32_at(bytes, at + 5),
                    vx: i32_at(bytes, at + 9),
                    vy: i32_at(bytes, at + 13),
                });
                at += LEN_SPAWN;
            }
            TAG_DESPAWN if at + LEN_DESPAWN <= bytes.len() => {
                events.push(Event::Despawn {
                    entity: EntityId::from_bits(u64_at(bytes, at + 1)),
                });
                at += LEN_DESPAWN;
            }
            _ => break,
        }
    }
    events
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(buf)
}

fn i32_at(bytes: &[u8], at: usize) -> i32 {
    let mut buf = [0u8; 4];
    buf.copy_from_slice(&bytes[at..at + 4]);
    i32::from_le_bytes(buf)
}
