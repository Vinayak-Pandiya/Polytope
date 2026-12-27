//! `RedbStore`: the M1 backend (`SPEC.md` 10.3). Opaque bytes only.

use std::path::Path;

use redb::{
    Builder, Database, DatabaseError, ReadOnlyDatabase, ReadableDatabase, ReadableTable,
    TableDefinition, TableError, TableHandle,
};

use crate::store::{
    ChunkKey, ChunkStore, LAYOUT_VERSION, Op, SNAPSHOT_SLOTS, StoreError, delta_key, head_key,
    snapshot_key,
};

const META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("meta");
const SNAPSHOTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("snapshots");
const HEADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("heads");
const HEAD_COPIES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("head_copies");
const DELTAS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("deltas");
const LAYOUT_KEY: &[u8] = b"layout";

fn be<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::Backend(e.to_string())
}

pub struct RedbStore {
    db: Database,
    pending: Vec<Op>,
}

impl RedbStore {
    /// Open or create the file. A new file gets the layout version; an
    /// existing one must match it. An existing file is looked at read-only first,
    /// so a refused one keeps every byte (opening for writing marks the file).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        // Without the check redb trusts the file, and a damaged one can panic.
        let mut options = Builder::new();
        options.set_check_integrity_on_open(true);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
            match options.open_read_only(&path) {
                Ok(db) => check_layout(&db)?,
                // Killed while open: only opening it for writing repairs it.
                Err(DatabaseError::RepairAborted) => {}
                Err(e) => return Err(be(e)),
            }
        }
        let db = options.create(path).map_err(be)?;
        let txn = db.begin_write().map_err(be)?;
        {
            let mut meta = txn.open_table(META).map_err(be)?;
            let found = meta
                .get(LAYOUT_KEY)
                .map_err(be)?
                .map(|v| v.value().first().copied().unwrap_or(0));
            match found {
                None => {
                    meta.insert(LAYOUT_KEY, [LAYOUT_VERSION].as_slice())
                        .map_err(be)?;
                }
                Some(v) if v != LAYOUT_VERSION => return Err(StoreError::LayoutVersion(v)),
                Some(_) => {}
            }
            txn.open_table(SNAPSHOTS).map_err(be)?;
            txn.open_table(HEADS).map_err(be)?;
            txn.open_table(HEAD_COPIES).map_err(be)?;
            txn.open_table(DELTAS).map_err(be)?;
        }
        txn.commit().map_err(be)?;
        Ok(Self {
            db,
            pending: Vec::new(),
        })
    }

    fn head_in(
        &self,
        table: TableDefinition<&[u8], &[u8]>,
        chunk: ChunkKey,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        let t = self.db.begin_read().map_err(be)?;
        let heads = t.open_table(table).map_err(be)?;
        let v = heads.get(head_key(chunk).as_slice()).map_err(be)?;
        Ok(v.map(|v| v.value().to_vec()))
    }
}

/// Refuses a file with another layout version, or with tables but no version (some
/// other program's). No tables at all is a file whose creation was cut short.
fn check_layout(db: &ReadOnlyDatabase) -> Result<(), StoreError> {
    let txn = db.begin_read().map_err(be)?;
    if txn.list_tables().map_err(be)?.next().is_none() {
        return Ok(());
    }
    let meta = match txn.open_table(META) {
        Err(TableError::TableDoesNotExist(_)) => return Err(not_a_save()),
        t => t.map_err(be)?,
    };
    match meta.get(LAYOUT_KEY).map_err(be)? {
        None => Err(not_a_save()),
        Some(v) => match v.value() {
            [LAYOUT_VERSION] => Ok(()),
            v => Err(StoreError::LayoutVersion(v.first().copied().unwrap_or(0))),
        },
    }
}

fn not_a_save() -> StoreError {
    StoreError::Backend("the file is a database, but not a Polytope save".into())
}

fn tick_of(k: &[u8]) -> u64 {
    u64::from_be_bytes(k[8..16].try_into().unwrap())
}

fn chunk_of(k: &[u8]) -> u64 {
    u64::from_be_bytes(k[..8].try_into().unwrap())
}

impl ChunkStore for RedbStore {
    fn put_snapshot(&mut self, chunk: ChunkKey, slot: u8, bytes: &[u8]) {
        self.pending.push(Op::Snapshot(chunk, slot, bytes.to_vec()));
    }
    fn put_head(&mut self, chunk: ChunkKey, bytes: &[u8]) {
        self.pending.push(Op::Head(chunk, bytes.to_vec()));
    }
    fn append_delta(&mut self, chunk: ChunkKey, tick: u64, bytes: &[u8]) {
        self.pending.push(Op::Delta(chunk, tick, bytes.to_vec()));
    }
    fn delete_deltas_through(&mut self, chunk: ChunkKey, tick: u64) {
        self.pending.push(Op::DeleteThrough(chunk, tick));
    }

    fn commit(&mut self) -> Result<(), StoreError> {
        let ops = std::mem::take(&mut self.pending);
        let txn = self.db.begin_write().map_err(be)?;
        {
            let mut snaps = txn.open_table(SNAPSHOTS).map_err(be)?;
            let mut heads = txn.open_table(HEADS).map_err(be)?;
            let mut copies = txn.open_table(HEAD_COPIES).map_err(be)?;
            let mut deltas = txn.open_table(DELTAS).map_err(be)?;
            for op in ops {
                match op {
                    Op::Snapshot(c, s, b) => {
                        if s >= SNAPSHOT_SLOTS {
                            return Err(StoreError::BadSlot(s));
                        }
                        snaps
                            .insert(snapshot_key(c, s).as_slice(), b.as_slice())
                            .map_err(be)?;
                    }
                    Op::Head(c, b) => {
                        for table in [&mut heads, &mut copies] {
                            table
                                .insert(head_key(c).as_slice(), b.as_slice())
                                .map_err(be)?;
                        }
                    }
                    Op::Delta(c, t, b) => {
                        let last = deltas
                            .range(delta_key(c, 0).as_slice()..=delta_key(c, u64::MAX).as_slice())
                            .map_err(be)?
                            .next_back()
                            .transpose()
                            .map_err(be)?
                            .map(|(k, _)| tick_of(k.value()));
                        if let Some(last) = last
                            && t <= last
                        {
                            // Dropping the txn aborts it.
                            return Err(StoreError::NonMonotonicTick {
                                chunk: c,
                                last,
                                tick: t,
                            });
                        }
                        deltas
                            .insert(delta_key(c, t).as_slice(), b.as_slice())
                            .map_err(be)?;
                    }
                    Op::DeleteThrough(c, t) => {
                        let mut keys = Vec::new();
                        for e in deltas
                            .range(delta_key(c, 0).as_slice()..=delta_key(c, t).as_slice())
                            .map_err(be)?
                        {
                            keys.push(e.map_err(be)?.0.value().to_vec());
                        }
                        for k in keys {
                            deltas.remove(k.as_slice()).map_err(be)?;
                        }
                    }
                }
            }
        }
        txn.commit().map_err(be)
    }

    fn discard(&mut self) {
        self.pending.clear();
    }

    fn get_snapshot(&self, chunk: ChunkKey, slot: u8) -> Result<Option<Vec<u8>>, StoreError> {
        let t = self.db.begin_read().map_err(be)?;
        let snaps = t.open_table(SNAPSHOTS).map_err(be)?;
        let v = snaps
            .get(snapshot_key(chunk, slot).as_slice())
            .map_err(be)?;
        Ok(v.map(|v| v.value().to_vec()))
    }

    fn get_head(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.head_in(HEADS, chunk)
    }

    fn get_head_copy(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.head_in(HEAD_COPIES, chunk)
    }

    fn deltas_from(
        &self,
        chunk: ChunkKey,
        from_tick: u64,
    ) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        let t = self.db.begin_read().map_err(be)?;
        let deltas = t.open_table(DELTAS).map_err(be)?;
        let mut out = Vec::new();
        for e in deltas
            .range(delta_key(chunk, from_tick).as_slice()..=delta_key(chunk, u64::MAX).as_slice())
            .map_err(be)?
        {
            let (k, v) = e.map_err(be)?;
            out.push((tick_of(k.value()), v.value().to_vec()));
        }
        Ok(out)
    }

    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError> {
        let t = self.db.begin_read().map_err(be)?;
        let snaps = t.open_table(SNAPSHOTS).map_err(be)?;
        let heads = t.open_table(HEADS).map_err(be)?;
        let deltas = t.open_table(DELTAS).map_err(be)?;
        let mut out = Vec::new();
        for e in snaps.iter().map_err(be)? {
            out.push(chunk_of(e.map_err(be)?.0.value()));
        }
        for e in heads.iter().map_err(be)? {
            out.push(chunk_of(e.map_err(be)?.0.value()));
        }
        // Jump past each chunk's run instead of walking every delta.
        let mut next = 0u64;
        loop {
            let first = deltas
                .range(delta_key(next, 0).as_slice()..)
                .map_err(be)?
                .next()
                .transpose()
                .map_err(be)?
                .map(|(k, _)| chunk_of(k.value()));
            let Some(c) = first else { break };
            out.push(c);
            match c.checked_add(1) {
                Some(n) => next = n,
                None => break,
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
}
