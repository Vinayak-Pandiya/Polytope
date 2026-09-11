//! The plonky2 oracle for polytope-field.
//!
//! Three tests:
//!
//! - `generate` (ignored) writes the golden tables into
//!   `crates/polytope-field/reference/`, plus the Provable-roll known answers
//!   into `crates/polytope-rng/reference/`. Run it by hand:
//!   `cargo test --test golden -- --ignored generate`
//! - `committed_tables_are_current` fails if the committed tables no longer
//!   match what plonky2 computes, so a stale table is noticed at regeneration
//!   time rather than trusted.
//! - `polytope_field_matches_plonky2` compares the transcription against
//!   plonky2 directly, on far more inputs than it is sensible to commit.
//!
//! None of this runs in CI. The engine is tested against the committed tables;
//! this crate is how those tables are produced and audited.

use std::fmt::Write as _;
use std::path::PathBuf;

use plonky2::hash::poseidon::{Poseidon, PoseidonHash};
use plonky2::plonk::config::Hasher;
use plonky2_field::goldilocks_field::GoldilocksField as F;
use plonky2_field::types::{Field, PrimeField64};

const P: u64 = 0xFFFF_FFFF_0000_0001;
const EPSILON: u64 = (1 << 32) - 1;

fn reference_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../polytope-field/reference")
}

/// Deterministic input stream. Committed and trivial, so the tables do not
/// depend on any RNG crate's version.
struct Stream(u64);

impl Stream {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn canonical(&mut self) -> u64 {
        loop {
            let v = self.next();
            if v < P {
                return v;
            }
        }
    }
}

/// Values chosen to sit on the boundaries the reductions care about: near
/// zero, near `2^32`, near `2^63`, near `p`, and powers of two whose products
/// land high enough to force `reduce128` through its borrow branch.
fn edge_values() -> Vec<u64> {
    let mut v = vec![
        0,
        1,
        2,
        3,
        EPSILON - 1,
        EPSILON,
        1 << 32,
        (1 << 32) + 1,
        (1 << 63) - 1,
        1 << 63,
        (1 << 63) + 1,
        P - 1,
        P - 2,
        P - EPSILON,
    ];
    for k in [1, 16, 31, 33, 40, 47, 48, 56, 60, 62] {
        v.push(1 << k);
    }
    let mut s = Stream(0x706F_6C79_746F_7065); // "polytope"
    for _ in 0..6 {
        v.push(s.canonical());
    }
    v.sort_unstable();
    v.dedup();
    assert!(v.iter().all(|&x| x < P));
    v
}

fn f(x: u64) -> F {
    F::from_canonical_u64(x)
}

fn c(x: F) -> u64 {
    x.to_canonical_u64()
}

fn permutation_inputs() -> Vec<[u64; 12]> {
    let mut rows = vec![
        [0; 12],
        [1; 12],
        [P - 1; 12],
        core::array::from_fn(|i| i as u64),
    ];
    for i in 0..12 {
        let mut hot = [0; 12];
        hot[i] = 1;
        rows.push(hot);
        let mut top = [0; 12];
        top[i] = P - 1;
        rows.push(top);
    }
    rows.push(core::array::from_fn(|i| 1u64 << (i * 5)));
    let mut s = Stream(0x7065_726D_7574_6521); // "permute!"
    for _ in 0..200 {
        rows.push(core::array::from_fn(|_| s.canonical()));
    }
    rows
}

fn hash_inputs() -> Vec<Vec<u64>> {
    let mut s = Stream(0x6861_7368_6E6F_7061); // "hashnopa"
    let mut rows = Vec::new();
    for len in 0..=17 {
        for _ in 0..2 {
            rows.push((0..len).map(|_| s.canonical()).collect());
        }
    }
    // The shape SimRng's Provable path uses: four u64s as eight 32-bit limbs.
    for _ in 0..16 {
        rows.push((0..8).map(|_| s.next() & EPSILON).collect());
    }
    rows
}

fn header(name: &str, columns: &str, rows: usize) -> String {
    format!(
        "# {name} -- golden vectors computed by plonky2 1.1.0.\n\
         #\n\
         # GENERATED FILE. Do not edit by hand, and do not regenerate in CI.\n\
         # Regenerate with crates/polytope-field-tests:\n\
         #   cargo test --test golden -- --ignored generate\n\
         #\n\
         # All values are canonical Goldilocks elements (below p).\n\
         # columns: {columns}\n\
         # rows: {rows}\n"
    )
}

fn field_ops_table() -> (String, usize) {
    let values = edge_values();
    let mut body = String::new();
    let (mut rows, mut borrows) = (0, 0);
    for &a in &values {
        for &b in &values {
            let product = (a as u128) * (b as u128);
            if (product as u64) < ((product >> 96) as u64) {
                borrows += 1;
            }
            let (fa, fb) = (f(a), f(b));
            writeln!(
                body,
                "{a}\t{b}\t{}\t{}\t{}",
                c(fa + fb),
                c(fa - fb),
                c(fa * fb)
            )
            .unwrap();
            rows += 1;
        }
    }
    // The whole point of the curated values: prove the rare branch is covered.
    assert!(
        borrows >= 10,
        "only {borrows} products reach reduce128's borrow branch"
    );
    (
        header("field_ops.tsv", "a  b  a+b  a-b  a*b", rows) + &body,
        rows,
    )
}

fn permutation_table() -> (String, usize) {
    let inputs = permutation_inputs();
    let mut body = String::new();
    for input in &inputs {
        let output = <F as Poseidon>::poseidon(input.map(f));
        let cols: Vec<String> = input
            .iter()
            .chain(output.map(c).iter())
            .map(u64::to_string)
            .collect();
        writeln!(body, "{}", cols.join("\t")).unwrap();
    }
    (
        header("permutation.tsv", "in0..in11  out0..out11", inputs.len()) + &body,
        inputs.len(),
    )
}

fn hash_table() -> (String, usize) {
    let inputs = hash_inputs();
    let mut body = String::new();
    for input in &inputs {
        let elements: Vec<F> = input.iter().copied().map(f).collect();
        let out = PoseidonHash::hash_no_pad(&elements).elements;
        let mut cols = vec![input.len().to_string()];
        cols.extend(input.iter().map(u64::to_string));
        cols.extend(out.map(c).iter().map(u64::to_string));
        writeln!(body, "{}", cols.join("\t")).unwrap();
    }
    (
        header(
            "hash_no_pad.tsv",
            "len  in0..in{len-1}  out0..out3",
            inputs.len(),
        ) + &body,
        inputs.len(),
    )
}

/// The Provable encoding from polytope-rng, restated here independently: each of
/// `(world_seed, tick, entity, tag)` as (low 32 bits, high 32 bits), in argument
/// order. Every limb is below 2^32 < p, so the encoding is injective.
fn provable_limbs(world: u64, tick: u64, entity: u64, tag: u64) -> [u64; 8] {
    let mut limbs = [0; 8];
    for (i, v) in [world, tick, entity, tag].into_iter().enumerate() {
        limbs[2 * i] = v & EPSILON;
        limbs[2 * i + 1] = v >> 32;
    }
    limbs
}

/// Known-answer values for `SimRng::roll` on the Provable path, computed by
/// plonky2's own sponge. This pins the path an M8 circuit has to reproduce to
/// the circuit's hash, end to end, rather than to our transcription of it.
fn rng_provable_table() -> String {
    let mut s = Stream(0x726E_6770_726F_7661); // "rngprova"
    let mut inputs = vec![
        [0, 0, 0, 0],
        [u64::MAX; 4],
        [u64::MAX, 0, 0, 0],
        [0, u64::MAX, 0, 0],
        [0, 0, u64::MAX, 0],
        [0, 0, 0, u64::MAX],
        [1, 0, 0, 0],
        [0, 0, 0, 1],
    ];
    for tick in 0..16 {
        inputs.push([42, tick, 7, 0x10AD]);
    }
    for tag in 0..8 {
        inputs.push([42, 1000, 7, tag]);
    }
    for _ in 0..24 {
        inputs.push([s.next(), s.next(), s.next(), s.next()]);
    }
    let mut body = String::new();
    for [w, t, e, tag] in &inputs {
        let limbs: Vec<F> = provable_limbs(*w, *t, *e, *tag)
            .into_iter()
            .map(f)
            .collect();
        let value = c(PoseidonHash::hash_no_pad(&limbs).elements[0]);
        writeln!(body, "{w}\t{t}\t{e}\t{tag}\t{value}").unwrap();
    }
    header(
        "rng_provable.tsv",
        "world_seed  tick  entity  tag  value",
        inputs.len(),
    ) + &body
}

fn tables() -> [(PathBuf, String); 4] {
    let rng_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../polytope-rng/reference");
    [
        (reference_dir().join("field_ops.tsv"), field_ops_table().0),
        (
            reference_dir().join("permutation.tsv"),
            permutation_table().0,
        ),
        (reference_dir().join("hash_no_pad.tsv"), hash_table().0),
        (rng_dir.join("rng_provable.tsv"), rng_provable_table()),
    ]
}

#[test]
#[ignore = "regenerates committed golden vectors; run by hand"]
fn generate() {
    for (path, contents) in tables() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        println!("wrote {}", path.display());
    }
}

#[test]
fn committed_tables_are_current() {
    for (path, expected) in tables() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let committed = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{name}: {e} -- run the `generate` test first"));
        assert!(
            committed.replace("\r\n", "\n") == expected,
            "{name} is stale: it no longer matches what plonky2 computes"
        );
    }
}

#[test]
fn polytope_field_matches_plonky2() {
    use polytope_field::{Goldilocks as G, hash_no_pad, permute};

    let mut s = Stream(0x6372_6F73_7363_6865); // "crossche"
    let g = |x: u64| G::from_u64(x);

    for _ in 0..200_000 {
        let (a, b) = (s.canonical(), s.canonical());
        assert_eq!(
            (g(a) * g(b)).to_canonical_u64(),
            c(f(a) * f(b)),
            "{a} * {b}"
        );
        assert_eq!(
            (g(a) + g(b)).to_canonical_u64(),
            c(f(a) + f(b)),
            "{a} + {b}"
        );
        assert_eq!(
            (g(a) - g(b)).to_canonical_u64(),
            c(f(a) - f(b)),
            "{a} - {b}"
        );
    }
    for _ in 0..5_000 {
        let input: [u64; 12] = core::array::from_fn(|_| s.canonical());
        let ours = permute(input.map(g)).map(G::to_canonical_u64);
        let theirs = <F as Poseidon>::poseidon(input.map(f)).map(c);
        assert_eq!(ours, theirs, "permutation of {input:?}");
    }
    for len in 0..40 {
        let input: Vec<u64> = (0..len).map(|_| s.canonical()).collect();
        let ours = hash_no_pad(&input.iter().copied().map(g).collect::<Vec<_>>());
        let theirs = PoseidonHash::hash_no_pad(&input.iter().copied().map(f).collect::<Vec<_>>());
        assert_eq!(
            ours.map(G::to_canonical_u64),
            theirs.elements.map(c),
            "hash of {len}"
        );
    }
}
