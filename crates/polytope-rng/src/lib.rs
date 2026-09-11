//! Counter-based simulation randomness -- PLAN.md C5, `SPEC.md` section 4.4.
//!
//! Every roll is a pure function of `(world_seed, tick, entity, purpose)`.
//! There is no state, no stream and no advancement order, so there is nothing
//! for two machines to disagree about except the inputs. [`SimRng`] is an
//! uninhabited type: it cannot be constructed, which is how "no state" is
//! enforced rather than promised.
//!
//! # Two derivation paths, chosen at the call site
//!
//! Some rolls -- loot, craft resolution, drop tables -- may have to be proved
//! inside a Plonky2 circuit at M8. Most never will be. The two need different
//! hashes: Poseidon over Goldilocks is Plonky2's native hash and cheap
//! in-circuit, while splitmix64 is fast natively but would be expensive to
//! prove. Using one hash for both would force every call site to change at M8.
//!
//! So the class travels in the [`Purpose`] tag, and the only way to make a
//! `Purpose` is [`Purpose::provable`] or [`Purpose::bulk`]. Every call site
//! therefore declares its class in a greppable constant:
//!
//! ```
//! use polytope_rng::{Purpose, SimRng};
//!
//! const LOOT_DROP: Purpose = Purpose::provable(0x4C4F_4F54);
//! const WANDER: Purpose = Purpose::bulk(0x5741_4E44);
//!
//! let drop = SimRng::roll(42, 1_000, 7, LOOT_DROP);
//! let step = SimRng::roll(42, 1_000, 7, WANDER);
//! assert_ne!(drop, step);
//! ```
//!
//! `grep -rn "Purpose::provable"` lists every roll an M8 circuit will need to
//! reproduce.

#![no_std]

#[cfg(test)]
extern crate std;

use polytope_field::{Goldilocks, hash_no_pad};
use polytope_fixed::Fx;

/// Which derivation path a roll takes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Class {
    /// Poseidon over Goldilocks, matching Plonky2 bit for bit, so the roll can
    /// be proved in-circuit at M8.
    Provable,
    /// splitmix64. Never proved; verified by recomputation instead.
    Bulk,
}

/// A call site's purpose: a tag unique to that site, and its [`Class`].
///
/// Two rolls on the same entity in the same tick with different tags never
/// collide by construction. Declare one `const` per call site.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Purpose {
    class: Class,
    tag: u64,
}

impl Purpose {
    pub const fn provable(tag: u64) -> Purpose {
        Purpose {
            class: Class::Provable,
            tag,
        }
    }

    pub const fn bulk(tag: u64) -> Purpose {
        Purpose {
            class: Class::Bulk,
            tag,
        }
    }

    pub const fn class(self) -> Class {
        self.class
    }

    pub const fn tag(self) -> u64 {
        self.tag
    }
}

/// Stateless simulation randomness. Uninhabited: there is nothing to construct
/// and nothing to advance.
pub enum SimRng {}

impl SimRng {
    /// The roll for `(world_seed, tick, entity, purpose)`.
    ///
    /// **Bulk**, exactly as `SPEC.md` section 4.4 writes it:
    /// `seed = splitmix64(hash64(world_seed, tick, entity, tag))`, then
    /// `value = splitmix64(seed)`, where `hash64` chains splitmix64 through the
    /// four inputs in argument order. Uniform over all of `u64`.
    ///
    /// **Provable**: each input as two 32-bit limbs, low then high, in argument
    /// order -- eight Goldilocks elements, each below `2^32 < p`, so the
    /// encoding is injective and cheap to range-check in a circuit -- hashed
    /// with Plonky2's `hash_no_pad`, keeping the first output element. Uniform
    /// over `[0, p)`, `p = 2^64 - 2^32 + 1`: the top `2^32 - 1` values of `u64`
    /// never occur, a bias of `2^-32` that no gameplay roll can observe.
    ///
    /// Both encodings are protocol. Changing either changes every recorded
    /// replay, and changing the Provable one breaks M8 circuit compatibility.
    pub fn roll(world_seed: u64, tick: u64, entity: u64, purpose: Purpose) -> u64 {
        match purpose.class {
            Class::Bulk => {
                let seed = splitmix64(hash64(world_seed, tick, entity, purpose.tag));
                splitmix64(seed)
            }
            Class::Provable => {
                let limbs = provable_limbs(world_seed, tick, entity, purpose.tag);
                hash_no_pad(&limbs)[0].to_canonical_u64()
            }
        }
    }

    /// The roll as an [`Fx`] in `[0, 1)`: its top 32 bits become the 32
    /// fractional bits, exactly. Uniform on both paths up to the Provable
    /// path's `2^-32` bias at the very top of the range.
    pub fn roll_unit(world_seed: u64, tick: u64, entity: u64, purpose: Purpose) -> Fx {
        Fx::from_bits((SimRng::roll(world_seed, tick, entity, purpose) >> 32) as i64)
    }
}

/// SplitMix64's output function applied to `x + golden gamma`: the first output
/// of a SplitMix64 generator seeded with `x`. Wrapping is intended -- this is
/// hashing on `u64`, not arithmetic on `Fx`.
const fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Chains splitmix64 through the four inputs. Each stage is a bijection of the
/// running state XORed with the next input, so for fixed earlier inputs every
/// later input maps one-to-one -- adjacent purpose tags cannot collide.
const fn hash64(a: u64, b: u64, c: u64, d: u64) -> u64 {
    splitmix64(splitmix64(splitmix64(splitmix64(a) ^ b) ^ c) ^ d)
}

fn provable_limbs(world_seed: u64, tick: u64, entity: u64, tag: u64) -> [Goldilocks; 8] {
    let words = [world_seed, tick, entity, tag];
    core::array::from_fn(|i| {
        let word = words[i / 2];
        let limb = if i % 2 == 0 {
            word & 0xFFFF_FFFF
        } else {
            word >> 32
        };
        Goldilocks::from_u64(limb)
    })
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// SplitMix64 against its published reference outputs, which are
    /// independent of this code: seed 0 gives 0xE220A8397B1DCDAF, and seed
    /// 1234567 gives the sequence below. The n-th output of a stream seeded
    /// with `s` is `splitmix64(s + (n - 1) * gamma)`.
    #[test]
    fn splitmix64_matches_its_published_reference() {
        assert_eq!(splitmix64(0), 0xE220_A839_7B1D_CDAF);
        let published = [
            6_457_827_717_110_365_317,
            3_203_168_211_198_807_973,
            9_817_491_932_198_370_423,
            4_593_380_528_125_082_431,
            16_408_922_859_458_223_821,
        ];
        for (n, &expected) in published.iter().enumerate() {
            let seed = 1_234_567u64.wrapping_add((n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            assert_eq!(splitmix64(seed), expected, "output {n}");
        }
    }

    /// The Provable path against known answers computed by plonky2's own
    /// sponge, in crates/polytope-field-tests. This is the path an M8 circuit
    /// has to reproduce, so it is pinned to the circuit's hash end to end.
    #[test]
    fn provable_rolls_match_plonky2() {
        let table = include_str!("../reference/rng_provable.tsv");
        let mut rows = 0;
        for line in table
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let v: Vec<u64> = line
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            let [world, tick, entity, tag, expected] = v[..] else {
                panic!("bad row {line:?}")
            };
            assert_eq!(
                SimRng::roll(world, tick, entity, Purpose::provable(tag)),
                expected,
                "{world} {tick} {entity} {tag}"
            );
            rows += 1;
        }
        let declared: usize = table
            .lines()
            .find_map(|l| l.strip_prefix("# rows: "))
            .and_then(|n| n.trim().parse().ok())
            .unwrap();
        assert_eq!(rows, declared, "truncated table");
    }

    /// Bulk known answers. Computed by this implementation, so they prove
    /// nothing about correctness -- splitmix64 itself is pinned above. What they
    /// pin is *stability*: CI asserts them on all three platforms, so any
    /// cross-platform difference, or any change to the protocol, fails here.
    #[test]
    fn bulk_rolls_are_pinned() {
        let cases: [((u64, u64, u64, u64), u64); 6] = [
            ((0, 0, 0, 0), 0xCBD3_7AD2_9B93_B094),
            (
                (u64::MAX, u64::MAX, u64::MAX, u64::MAX),
                0x1E0F_FF48_9126_951B,
            ),
            ((42, 1_000, 7, 0x5741_4E44), 0xC5FD_6795_3E50_F3DE),
            ((42, 1_000, 7, 0x5741_4E45), 0x96B8_9A52_FA3F_765C),
            ((1, 0, 0, 0), 0xFC1F_9D47_C1A5_266C),
            ((0, 0, 0, 1), 0x982C_8176_B8AE_2182),
        ];
        for ((world, tick, entity, tag), expected) in cases {
            let got = SimRng::roll(world, tick, entity, Purpose::bulk(tag));
            assert_eq!(got, expected, "{world} {tick} {entity} {tag}: got {got:#X}");
        }
    }

    #[test]
    fn same_inputs_same_roll_and_classes_differ() {
        let loot = Purpose::provable(9);
        let wander = Purpose::bulk(9);
        assert_eq!(SimRng::roll(1, 2, 3, loot), SimRng::roll(1, 2, 3, loot));
        assert_ne!(SimRng::roll(1, 2, 3, loot), SimRng::roll(1, 2, 3, wander));
        assert_eq!(loot.class(), Class::Provable);
        assert_eq!(wander.class(), Class::Bulk);
        assert_eq!(loot.tag(), wander.tag());
    }

    #[test]
    fn roll_unit_is_the_top_half_in_zero_to_one() {
        for class in [Purpose::bulk(3), Purpose::provable(3)] {
            for tick in 0..256 {
                let unit = SimRng::roll_unit(5, tick, 11, class);
                assert!(unit >= Fx::ZERO && unit < Fx::ONE, "{unit}");
                assert_eq!(
                    unit.to_bits(),
                    (SimRng::roll(5, tick, 11, class) >> 32) as i64
                );
            }
        }
    }

    /// Chi-square uniformity over `bins`, below the mean plus six standard
    /// deviations (`dof + 6 sqrt(2 dof)`).
    ///
    /// Integer-only, because this crate's tests are linted like its code. With
    /// `n` samples, `chi2 = sum (b c - n)^2 / (b n)`, so the comparison is exact
    /// once both sides are multiplied by `b n`. Deterministic: the inputs are
    /// fixed, so it passes or fails permanently rather than flaking.
    fn uniform(values: impl Iterator<Item = u64>, bins: u64) -> bool {
        let mut counts = std::vec![0u128; bins as usize];
        let mut n = 0u128;
        for v in values {
            counts[(v % bins) as usize] += 1;
            n += 1;
        }
        let b = u128::from(bins);
        let num: u128 = counts.iter().map(|&c| (b * c).abs_diff(n).pow(2)).sum();
        let dof = b - 1;
        let sd = (1u128..).find(|s| s * s >= 2 * dof).unwrap();
        num < (dof + 6 * sd) * b * n
    }

    /// Negative control. A statistical test that cannot fail proves nothing, so
    /// the one above has to be seen rejecting bias it should reject.
    #[test]
    fn uniformity_test_rejects_biased_streams() {
        // Values confined to 0..200 leave 56 of 256 bins empty.
        assert!(!uniform((0..65_536u64).map(|t| t % 200), 256));
        // Every 50th value forced into bin 0: a 2% skew, otherwise uniform.
        assert!(!uniform(
            (0..65_536u64).map(|t| if t % 50 == 0 { 0 } else { t }),
            256
        ));
        // And the unbiased counterpart passes.
        assert!(uniform(0..65_536u64, 256));
    }

    #[test]
    fn bulk_output_is_uniform() {
        // The low byte and the high byte: bias can hide in either end.
        for shift in [0, 56] {
            let values = (0..65_536u64).map(|t| SimRng::roll(1, t, 2, Purpose::bulk(3)) >> shift);
            assert!(uniform(values, 256), "byte at bit {shift}");
        }
    }

    #[test]
    fn provable_output_is_uniform() {
        // Poseidon is slower, so fewer samples and fewer bins.
        for shift in [0, 58] {
            let values =
                (0..16_384u64).map(|t| SimRng::roll(1, t, 2, Purpose::provable(3)) >> shift);
            assert!(uniform(values, 64), "bits at {shift}");
        }
    }

    /// Adjacent purpose tags must not produce related rolls. For independent
    /// uniform 64-bit values the Hamming distance averages 32 with a standard
    /// deviation of 4, so over 4096 pairs the mean sits within 0.0625 of 32 at
    /// one sigma. The bound below is eight sigma.
    #[test]
    fn adjacent_purpose_tags_are_uncorrelated() {
        for make in [Purpose::bulk as fn(u64) -> Purpose, Purpose::provable] {
            let mut total = 0u64;
            for tick in 0..4096 {
                let a = SimRng::roll(77, tick, 5, make(1000));
                let b = SimRng::roll(77, tick, 5, make(1001));
                total += u64::from((a ^ b).count_ones());
            }
            // mean within [31.5, 32.5]  <=>  total within [31.5, 32.5] * 4096
            assert!(
                (129_024..=133_120).contains(&total),
                "mean Hamming distance {}/4096",
                total
            );
        }
    }
}
