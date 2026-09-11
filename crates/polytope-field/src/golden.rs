//! Golden tests against the committed plonky2 vectors in `reference/`.
//!
//! This is what CI runs. plonky2 itself never builds here: the tables were
//! produced by `crates/polytope-field-tests` and are read as plain integers.

use std::vec::Vec;

use crate::{Goldilocks, hash_no_pad, permute};

const FIELD_OPS: &str = include_str!("../reference/field_ops.tsv");
const PERMUTATION: &str = include_str!("../reference/permutation.tsv");
const HASH_NO_PAD: &str = include_str!("../reference/hash_no_pad.tsv");

fn rows(table: &str) -> impl Iterator<Item = Vec<u64>> + '_ {
    table
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            line.split_whitespace()
                .map(|v| v.parse().unwrap_or_else(|_| panic!("bad value {v:?}")))
                .collect()
        })
}

/// Compared against each file's own `# rows:` header, so a truncated table
/// fails instead of quietly testing less.
fn assert_complete(name: &str, table: &str) -> usize {
    let declared: usize = table
        .lines()
        .find_map(|line| line.strip_prefix("# rows: "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("{name} has no `# rows:` header"));
    let actual = rows(table).count();
    assert_eq!(actual, declared, "{name}");
    actual
}

fn g(x: u64) -> Goldilocks {
    Goldilocks::from_u64(x)
}

#[test]
fn field_ops_match_plonky2() {
    assert_complete("field_ops.tsv", FIELD_OPS);
    let mut borrows = 0;
    for row in rows(FIELD_OPS) {
        let [a, b, sum, diff, product] = row[..] else {
            panic!("bad row {row:?}")
        };
        assert_eq!((g(a) + g(b)).to_canonical_u64(), sum, "{a} + {b}");
        assert_eq!((g(a) - g(b)).to_canonical_u64(), diff, "{a} - {b}");
        assert_eq!((g(a) * g(b)).to_canonical_u64(), product, "{a} * {b}");
        let wide = (a as u128) * (b as u128);
        if (wide as u64) < ((wide >> 96) as u64) {
            borrows += 1;
        }
    }
    // The table exists largely to cover this branch. If a regeneration ever
    // loses those rows, this says so instead of passing on easier inputs.
    assert!(
        borrows >= 10,
        "reduce128's borrow branch reached only {borrows} times"
    );
}

#[test]
fn permutation_matches_plonky2() {
    assert!(assert_complete("permutation.tsv", PERMUTATION) >= 200);
    for row in rows(PERMUTATION) {
        assert_eq!(row.len(), 24, "bad row {row:?}");
        let input: [Goldilocks; 12] = core::array::from_fn(|i| g(row[i]));
        let expected: [u64; 12] = core::array::from_fn(|i| row[12 + i]);
        assert_eq!(permute(input).map(Goldilocks::to_canonical_u64), expected);
    }
}

#[test]
fn hash_no_pad_matches_plonky2() {
    assert_complete("hash_no_pad.tsv", HASH_NO_PAD);
    for row in rows(HASH_NO_PAD) {
        let len = row[0] as usize;
        assert_eq!(row.len(), 1 + len + 4, "bad row {row:?}");
        let input: Vec<Goldilocks> = row[1..=len].iter().copied().map(g).collect();
        let expected: [u64; 4] = core::array::from_fn(|i| row[1 + len + i]);
        assert_eq!(
            hash_no_pad(&input).map(Goldilocks::to_canonical_u64),
            expected,
            "len {len}"
        );
    }
}

/// Plonky2's overwrite-mode sponge absorbs nothing for empty input, so the
/// output is the zero state. Pinned because a different sponge would not.
#[test]
fn empty_input_hashes_to_zero() {
    assert_eq!(hash_no_pad(&[]), [Goldilocks::ZERO; 4]);
}
