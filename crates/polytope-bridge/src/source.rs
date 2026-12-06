//! The shared section source and the precomputed default-leaf table.
//!
//! Generated content is `f(descriptor, section_index)` and pure, but a
//! worldgen `Generator` keeps unsynchronised caches, so it cannot be shared:
//! every thread builds its own source from a [`SourceFactory`].
//!
//! # Cold start
//!
//! The first world root needs the generated leaf hash of every one of the
//! 32768 sections; computed one after another that is seconds. Each leaf is a
//! pure function of its index, so [`build_table`] computes them on several
//! threads into a table indexed by section. The tree fold stays on the sim
//! thread and consumes the table, so every root is exactly the one the
//! sequential computation gives, whatever the thread count.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use polytope_sim_core::{Deposit, Hash, SectionSource};
use polytope_voxel::{LocalPos, SECTION_COUNT, Section, SectionIndex};

/// Builds a fresh source of the same world on the calling thread. Every call
/// must give an equivalent (equally pure) source.
pub type SourceFactory = Arc<dyn Fn() -> Box<dyn SectionSource> + Send + Sync>;

/// The table, filled once by [`build_table`].
pub(crate) type Table = Arc<OnceLock<Vec<Hash>>>;

/// A [`SectionSource`] over `inner` whose `default_leaf` is a table lookup
/// once the table is filled, and `inner`'s own (the same value) before.
#[derive(Debug)]
pub(crate) struct Leaves {
    inner: Box<dyn SectionSource>,
    table: Table,
}

/// Sections per column (the `y` extent). A thread takes a whole column at a
/// time so its generator's column cache is hit for the other 31 sections.
const COLUMN: usize = 32;

impl Leaves {
    pub(crate) fn new(inner: Box<dyn SectionSource>, table: Table) -> Leaves {
        Leaves { inner, table }
    }
}

/// Computes every default leaf on `threads` threads. `None` if `stop` was
/// raised first (the sim thread is shutting down).
pub(crate) fn build_table(
    factory: &SourceFactory,
    threads: usize,
    stop: &AtomicBool,
) -> Option<Vec<Hash>> {
    let next = AtomicUsize::new(0);
    let parts = Mutex::new(Vec::new());
    let panic: Mutex<Option<Box<dyn Any + Send>>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                let work = catch_unwind(AssertUnwindSafe(|| {
                    let source = factory();
                    let mut mine = Vec::new();
                    while !stop.load(Ordering::Relaxed) {
                        let column = next.fetch_add(1, Ordering::Relaxed);
                        if column >= SECTION_COUNT / COLUMN {
                            break;
                        }
                        for y in 0..COLUMN {
                            let bits = column | (y << 10);
                            let index = SectionIndex::from_bits(bits as u16).expect("in range");
                            mine.push((bits, source.default_leaf(index)));
                        }
                    }
                    mine
                }));
                match work {
                    Ok(mine) => parts.lock().unwrap_or_else(|e| e.into_inner()).push(mine),
                    Err(payload) => {
                        next.store(SECTION_COUNT, Ordering::Relaxed);
                        panic
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_or_insert(payload);
                    }
                }
            });
        }
    });
    // Re-raised here, on the sim thread, so `health` reports the real message.
    if let Some(payload) = panic.into_inner().unwrap_or_else(|e| e.into_inner()) {
        resume_unwind(payload);
    }
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let mut table = vec![[0u8; 32]; SECTION_COUNT];
    for (bits, leaf) in parts
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .concat()
    {
        table[bits] = leaf;
    }
    Some(table)
}

impl SectionSource for Leaves {
    fn generate(&self, index: SectionIndex) -> Section {
        self.inner.generate(index)
    }

    fn default_leaf(&self, index: SectionIndex) -> Hash {
        match self.table.get() {
            Some(table) => table[usize::from(index.bits())],
            None => self.inner.default_leaf(index),
        }
    }

    fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        self.inner.deposit(index, local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::{MaterialId, Voxel};

    #[derive(Debug)]
    struct Varied;

    impl SectionSource for Varied {
        fn generate(&self, index: SectionIndex) -> Section {
            let m = 1 + (index.bits() % 11);
            Section::uniform(Voxel::new(MaterialId(m), 255).unwrap())
        }
    }

    /// The table is the sequential computation whatever the thread count.
    #[test]
    fn table_is_thread_count_independent() {
        let factory: SourceFactory = Arc::new(|| Box::new(Varied));
        let stop = AtomicBool::new(false);
        let source = factory();
        let want: Vec<Hash> = (0..SECTION_COUNT)
            .map(|b| source.default_leaf(SectionIndex::from_bits(b as u16).unwrap()))
            .collect();
        for threads in [1, 3, 8] {
            assert_eq!(build_table(&factory, threads, &stop).unwrap(), want);
        }
        stop.store(true, Ordering::Relaxed);
        assert!(build_table(&factory, 2, &stop).is_none());
    }
}
