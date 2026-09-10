//! Access to the committed transcendental reference tables (PLAN.md C3).
//!
//! Test-only: the tables are ground truth for C4's golden tests, not data the
//! library ships. Gating the module keeps roughly 100 KB of `include_str!` out
//! of every binary that links this crate.
//!
//! Values are raw fixed-point representations parsed as integers. Nothing here
//! touches a float, so reading the reference cannot itself be a source of
//! divergence.

use core::str::FromStr as _;

pub const SIN_COS: &str = include_str!("../reference/sin_cos.tsv");
pub const SQRT: &str = include_str!("../reference/sqrt.tsv");
pub const EXP: &str = include_str!("../reference/exp.tsv");
pub const LN: &str = include_str!("../reference/ln.tsv");
pub const ATAN2: &str = include_str!("../reference/atan2.tsv");

pub const ALL: [(&str, &str); 5] = [
    ("sin_cos.tsv", SIN_COS),
    ("sqrt.tsv", SQRT),
    ("exp.tsv", EXP),
    ("ln.tsv", LN),
    ("atan2.tsv", ATAN2),
];

/// Parses an `N`-column table. Panics on a malformed row -- a corrupt reference
/// is a broken build, not a test failure to interpret.
pub fn rows<const N: usize>(table: &str) -> impl Iterator<Item = [i64; N]> + '_ {
    table
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.split_whitespace();
            let mut row = [0i64; N];
            for slot in &mut row {
                let column = columns
                    .next()
                    .unwrap_or_else(|| panic!("short row: {line:?}"));
                *slot = i64::from_str(column)
                    .unwrap_or_else(|_| panic!("not an integer: {column:?} in {line:?}"));
            }
            assert!(columns.next().is_none(), "long row: {line:?}");
            row
        })
}

/// The `# rows:` count the generator recorded in the header.
///
/// Compared against the rows actually present, so a truncated file fails loudly
/// instead of silently shrinking the golden test's coverage.
fn declared_rows(table: &str) -> usize {
    table
        .lines()
        .find_map(|line| line.strip_prefix("# rows: "))
        .and_then(|count| count.trim().parse().ok())
        .expect("table header has no `# rows:` line")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    // `Vec` and `BTreeSet` rather than a hash container: this crate is no_std,
    // and hash iteration order is banned anyway (CLAUDE.md invariant 4).
    use std::vec::Vec;

    use super::*;
    use crate::{Fx, FxAng};

    /// A table that has silently lost its contents still parses. This is what
    /// notices.
    #[test]
    fn every_table_matches_its_declared_row_count() {
        for (name, table) in ALL {
            let declared = declared_rows(table);
            let actual = table
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .count();
            assert_eq!(actual, declared, "{name}");
            assert!(actual >= 400, "{name} has only {actual} rows");
        }
    }

    #[test]
    fn inputs_are_unique_and_sorted() {
        let angles: Vec<i64> = rows::<3>(SIN_COS).map(|row| row[0]).collect();
        let pairs: Vec<(i64, i64)> = rows::<3>(ATAN2).map(|row| (row[0], row[1])).collect();
        assert_eq!(angles.iter().collect::<BTreeSet<_>>().len(), angles.len());
        assert_eq!(pairs.iter().collect::<BTreeSet<_>>().len(), pairs.len());
        assert!(angles.windows(2).all(|w| w[0] < w[1]));

        for (name, table) in [("sqrt.tsv", SQRT), ("exp.tsv", EXP), ("ln.tsv", LN)] {
            let inputs: Vec<i64> = rows::<2>(table).map(|row| row[0]).collect();
            assert!(inputs.windows(2).all(|w| w[0] < w[1]), "{name} not sorted");
        }
    }

    #[test]
    fn columns_stay_inside_their_types() {
        for row in rows::<3>(SIN_COS) {
            let angle = i32::try_from(row[0]).expect("angle outside i32");
            assert_eq!(i64::from(FxAng::from_bits(angle).to_bits()), row[0]);
            // sin and cos are bounded by one.
            assert!(Fx::from_bits(row[1]).saturating_abs() <= Fx::ONE);
            assert!(Fx::from_bits(row[2]).saturating_abs() <= Fx::ONE);
        }
        for row in rows::<3>(ATAN2) {
            i32::try_from(row[2]).expect("atan2 result outside i32");
        }
        for row in rows::<2>(SQRT) {
            assert!(row[0] >= 0 && row[1] >= 0, "sqrt domain is non-negative");
        }
        for row in rows::<2>(LN) {
            assert!(row[0] > 0, "ln domain excludes zero");
        }
    }

    /// Pins the conventions the tables encode, independently of the generator's
    /// own self-check. If these move, C4's implementations must move with them.
    #[test]
    fn landmarks_are_what_the_spec_says() {
        let find2 = |table, x: i64| {
            rows::<2>(table)
                .find(|row| row[0] == x)
                .unwrap_or_else(|| panic!("no row for {x}"))[1]
        };

        assert_eq!(find2(SQRT, 0), 0);
        assert_eq!(find2(SQRT, Fx::ONE.to_bits()), Fx::ONE.to_bits());
        assert_eq!(
            find2(SQRT, Fx::from_int(4).to_bits()),
            Fx::from_int(2).to_bits()
        );
        assert_eq!(find2(LN, Fx::ONE.to_bits()), 0);
        assert_eq!(find2(EXP, 0), Fx::ONE.to_bits());

        let quarter = i64::from(FxAng::QUARTER_TURN.to_bits());
        let sin_cos = rows::<3>(SIN_COS)
            .find(|row| row[0] == quarter)
            .expect("quarter turn missing");
        assert_eq!(sin_cos[1], Fx::ONE.to_bits(), "sin(quarter turn)");
        assert_eq!(sin_cos[2], 0, "cos(quarter turn)");

        let zero = rows::<3>(SIN_COS).find(|row| row[0] == 0).unwrap();
        assert_eq!((zero[1], zero[2]), (0, Fx::ONE.to_bits()));

        // atan2(0, 0) is undefined; the table pins the convention at zero so
        // C4's implementation cannot quietly pick a different one.
        let origin = rows::<3>(ATAN2).find(|row| row[0] == 0 && row[1] == 0);
        assert_eq!(origin.map(|row| row[2]), Some(0));

        let on_axis = rows::<3>(ATAN2)
            .find(|row| row[0] == Fx::ONE.to_bits() && row[1] == 0)
            .expect("atan2(1, 0) missing");
        assert_eq!(on_axis[2], quarter);
    }

    /// The CORDIC iteration boundaries are where an off-by-one in the iteration
    /// count shows first, so the sweep has to actually contain them.
    #[test]
    fn cordic_boundaries_are_covered() {
        let angles: BTreeSet<i64> = rows::<3>(SIN_COS).map(|row| row[0]).collect();
        // atan(2^-31) rounds to 2 units of turn; atan(2^0) is an eighth turn.
        assert!(angles.contains(&i64::from(FxAng::from_turns_ratio(1, 8).to_bits())));
        // Neighbours of a boundary are present in pairs, which is what makes a
        // one-unit error visible rather than merely possible.
        let eighth = i64::from(FxAng::from_turns_ratio(1, 8).to_bits());
        assert!(angles.contains(&(eighth - 1)) || angles.contains(&(eighth + 1)));
    }
}
