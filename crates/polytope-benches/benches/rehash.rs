//! M1 `SPEC.md` section 15: "rehash after single-voxel edit < 0.2 ms".
//!
//! Each iteration is one `Section::set` through the voxel branch followed by
//! `VoxelBranch::root` -- canonicalize, leaf hash, 15 nodes -- on a branch
//! whose first root was taken in setup. Every iteration starts from a fresh
//! clone of that branch (clone and drop are outside the timing), so each
//! measures exactly one edit of the named kind.
//!
//! Fixture with `d` distinct values: background `bg` everywhere; entries
//! `1..d-1` at two adjacent voxels each from voxel 1002 on; one `lone` value
//! at voxel 30,000 only. Edits:
//!
//! - `index`:  voxel 20,000 := lone -- one index changes, palette order and
//!   membership do not.
//! - `add`:    voxel 20,000 := a value not in the section.
//! - `remove`: voxel 30,000 := bg -- the last occurrence of lone goes.
//! - `order`:  voxel 0 := lone -- lone becomes the first-occurring entry.

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use polytope_voxel::{LocalPos, MaterialId, Section, SectionIndex, Voxel, VoxelBranch};
use std::hint::black_box;

fn vox(k: usize) -> Voxel {
    Voxel::new(MaterialId(1 + k as u16), 200).unwrap()
}

fn pos(i: usize) -> LocalPos {
    LocalPos::from_index(i).unwrap()
}

const BG: usize = 0;
const LONE: usize = 9000;
const NEW: usize = 9001;

/// `d` distinct values as described above; `d == 1` is uniform, `d == 0`
/// stands for dense (5000 unique values plus background).
fn section(d: usize) -> Section {
    let mut s = Section::uniform(vox(BG));
    if d == 0 {
        for i in 1..=5000 {
            s.set(pos(i * 6), vox(10_000 + i));
        }
        s.set(pos(30_000), vox(LONE));
    } else if d >= 2 {
        for k in 1..d - 1 {
            s.set(pos(1000 + 2 * k), vox(k));
            s.set(pos(1001 + 2 * k), vox(k));
        }
        s.set(pos(30_000), vox(LONE));
    }
    s
}

fn branch(d: usize) -> VoxelBranch {
    let mut b = VoxelBranch::new();
    let s = section(d);
    b.section_mut(INDEX, || s);
    b.root(default_leaf);
    b
}

const INDEX: SectionIndex = match SectionIndex::from_bits(0) {
    Some(i) => i,
    None => panic!(),
};

fn default_leaf(_: SectionIndex) -> [u8; 32] {
    [7; 32]
}

fn rehash(c: &mut Criterion) {
    let mut group = c.benchmark_group("M1 section 15: edit + root");
    let shapes: [(&str, usize); 6] = [
        ("uniform", 1),
        ("2-value", 2),
        ("17-entry", 17),
        ("256-entry", 256),
        ("4096-entry", 4096),
        ("dense", 0),
    ];
    let edits: [(&str, usize, usize); 4] = [
        ("index", 20_000, LONE),
        ("add", 20_000, NEW),
        ("remove", 30_000, BG),
        ("order", 0, LONE),
    ];
    for (shape, d) in shapes {
        let fixture = branch(d);
        for (edit, at, value) in edits {
            // Uniform has no palette: only `add` means anything there.
            if d == 1 && edit != "add" {
                continue;
            }
            group.bench_function(format!("{shape} {edit}"), |b| {
                b.iter_batched_ref(
                    || fixture.clone(),
                    |br| {
                        br.section_mut(INDEX, || unreachable!())
                            .set(pos(at), vox(value));
                        black_box(br.root(default_leaf))
                    },
                    BatchSize::LargeInput,
                )
            });
        }
    }
    group.finish();
}

criterion_group!(benches, rehash);
criterion_main!(benches);
