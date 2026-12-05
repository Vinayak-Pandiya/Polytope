//! `InMemoryStore`: the reference backend for tests. Same key bytes as redb.

use std::collections::BTreeMap;

use crate::store::{ChunkKey, ChunkStore, Op, StoreError, delta_key, snapshot_key};

#[derive(Default, Clone)]
struct State {
    snapshots: BTreeMap<[u8; 8], Vec<u8>>,
    deltas: BTreeMap<[u8; 16], Vec<u8>>,
}

#[derive(Default)]
pub struct InMemoryStore {
    state: State,
    pending: Vec<Op>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn chunk_range(chunk: ChunkKey, lo: u64, hi: u64) -> std::ops::RangeInclusive<[u8; 16]> {
    delta_key(chunk, lo)..=delta_key(chunk, hi)
}

impl ChunkStore for InMemoryStore {
    fn put_snapshot(&mut self, chunk: ChunkKey, bytes: &[u8]) {
        self.pending.push(Op::Snapshot(chunk, bytes.to_vec()));
    }
    fn append_delta(&mut self, chunk: ChunkKey, tick: u64, bytes: &[u8]) {
        self.pending.push(Op::Delta(chunk, tick, bytes.to_vec()));
    }
    fn delete_deltas_through(&mut self, chunk: ChunkKey, tick: u64) {
        self.pending.push(Op::DeleteThrough(chunk, tick));
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        // ponytail: clone-and-swap for atomicity; test backend only.
        let mut next = self.state.clone();
        for op in std::mem::take(&mut self.pending) {
            match op {
                Op::Snapshot(c, b) => {
                    next.snapshots.insert(snapshot_key(c), b);
                }
                Op::Delta(c, t, b) => {
                    if let Some((k, _)) = next.deltas.range(chunk_range(c, 0, u64::MAX)).next_back()
                    {
                        let last = u64::from_be_bytes(k[8..].try_into().unwrap());
                        if t <= last {
                            return Err(StoreError::NonMonotonicTick {
                                chunk: c,
                                last,
                                tick: t,
                            });
                        }
                    }
                    next.deltas.insert(delta_key(c, t), b);
                }
                Op::DeleteThrough(c, t) => {
                    let keys: Vec<_> = next
                        .deltas
                        .range(chunk_range(c, 0, t))
                        .map(|(k, _)| *k)
                        .collect();
                    for k in keys {
                        next.deltas.remove(&k);
                    }
                }
            }
        }
        self.state = next;
        Ok(())
    }

    fn discard(&mut self) {
        self.pending.clear();
    }

    fn get_snapshot(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.state.snapshots.get(&snapshot_key(chunk)).cloned())
    }

    fn deltas_from(
        &self,
        chunk: ChunkKey,
        from_tick: u64,
    ) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        Ok(self
            .state
            .deltas
            .range(chunk_range(chunk, from_tick, u64::MAX))
            .map(|(k, v)| (u64::from_be_bytes(k[8..].try_into().unwrap()), v.clone()))
            .collect())
    }

    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError> {
        let mut out: Vec<ChunkKey> = self
            .state
            .snapshots
            .keys()
            .map(|k| u64::from_be_bytes(*k))
            .chain(
                self.state
                    .deltas
                    .keys()
                    .map(|k| u64::from_be_bytes(k[..8].try_into().unwrap())),
            )
            .collect();
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
}
