//! What a scenario observed -- PLAN.md G1.
//!
//! A transcript is the harness's answer to "what happened?", and it is the thing
//! compared across runs and platforms. So it is canonically encoded, for the
//! same reasons `SPEC.md` section 5 gives for the state hash: little-endian raw
//! integers, a declared field order, and nothing that could be written two ways.
//!
//! # Sorted, not append-ordered
//!
//! Events are recorded by two async tasks running under turmoil's scheduler.
//! That scheduler is deterministic today -- node order is fixed, and
//! `enable_random_order` is on the lint's denylist precisely so it stays fixed --
//! but the transcript does not rely on it. Events are sorted by
//! `(tick, node, kind, payload)` before encoding, so the recorded order is a
//! property of what happened rather than of who got scheduled first.
//!
//! That is a deliberate belt-and-braces choice. If turmoil ever changed its
//! scheduling, the transcript would keep comparing equal and only a real
//! behavioural difference would show up, which is the failure mode worth having.
//!
//! # The digest is not BLAKE3
//!
//! `SPEC.md` section 2 puts BLAKE3 at `polytope-sim-core` and nowhere below or
//! beside it, and netsim's only declared edge is to that crate, which does not
//! re-export a general-purpose hasher. [`digest`] is therefore a local 64-bit
//! mixer, the same shape as `polytope-testsim`'s `trace::fingerprint`.
//!
//! It is not cryptographic and does not need to be: its whole job is to pin a
//! scenario's outcome as a committed constant so a cross-platform difference
//! fails a test. The authoritative comparison is the encoded bytes; the digest
//! is what a test can hold in one line.

use std::collections::BTreeMap;

/// Which node an event happened on. Two nodes at M0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Node {
    A,
    B,
}

impl Node {
    pub const fn index(self) -> u8 {
        match self {
            Node::A => 0,
            Node::B => 1,
        }
    }

    pub const fn peer(self) -> Node {
        match self {
            Node::A => Node::B,
            Node::B => Node::A,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Node::A => "a",
            Node::B => "b",
        }
    }
}

/// What a node did on a tick.
///
/// `Sent` and `Received` only. There is deliberately no `Lost` event: a node
/// cannot observe that its peer's datagram was dropped, and a transcript that
/// recorded it would be recording the harness's intent rather than the nodes'
/// observations. Whether a fault fired is a separate question, answered by
/// [`FaultTally`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Event {
    Sent,
    Received,
}

impl Event {
    const fn tag(self) -> u8 {
        match self {
            Event::Sent => 0,
            Event::Received => 1,
        }
    }
}

/// One observation: a node, on a tick, sent or received one commitment.
///
/// Field order here is also the sort order, and `seq` sits before `commitment`
/// deliberately. Canonical sorting is what keeps turmoil's task scheduling out
/// of the transcript, but sorting by commitment bytes would also destroy the one
/// thing a reordering scenario is about: the order things actually arrived in.
/// `seq` preserves it through the sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Record {
    pub tick: u64,
    pub node: Node,
    pub event: Event,
    /// This node's own count of the events it has observed, in observation
    /// order. Monotonic per node across the whole run.
    pub seq: u32,
    /// The per-tick state root being exchanged (`SPEC.md` section 5).
    pub commitment: [u8; 32],
}

/// How many **ticks** carried each fault class.
///
/// Tick counts, not message counts -- a tick where the link was down is one
/// `partitioned` regardless of how many datagrams it swallowed. There is
/// deliberately no `total()`: the four counters overlap (a tick can be both lost
/// and delayed), so any sum of them is a number with no meaning.
///
/// Counted at the point of application, not read back from the schedule. A
/// schedule that says "drop this tick" and a harness that forgets to apply it
/// both produce perfectly deterministic transcripts, and only a tally taken
/// where the fault is applied can tell them apart. PLAN.md G2's acceptance is
/// about the fault *pattern*, which means the faults have to happen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FaultTally {
    pub lost: u32,
    pub partitioned: u32,
    pub reordered: u32,
    pub delayed: u32,
}

/// Everything one run of a scenario produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transcript {
    pub seed: u64,
    pub ticks: u64,
    /// Sorted canonically; see the module docs.
    pub records: Vec<Record>,
    pub faults: FaultTally,
}

const MAGIC: &[u8; 8] = b"PLYNETTR";
const VERSION: u8 = 1;

impl Transcript {
    /// Sorts the records into canonical order. Called once, at the end of a run.
    pub(crate) fn finish(
        seed: u64,
        ticks: u64,
        mut records: Vec<Record>,
        faults: FaultTally,
    ) -> Transcript {
        records.sort_unstable();
        Transcript {
            seed,
            ticks,
            records,
            faults,
        }
    }

    /// The canonical encoding. Two runs agree if and only if these bytes match.
    ///
    /// The fault tally is deliberately **not** encoded. It describes what the
    /// harness did to the link, not what the nodes observed, and folding it in
    /// would let a change in fault bookkeeping look like a change in behaviour.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.records.len() * 46);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.ticks.to_le_bytes());
        out.extend_from_slice(&(self.records.len() as u32).to_le_bytes());
        for record in &self.records {
            out.extend_from_slice(&record.tick.to_le_bytes());
            out.push(record.node.index());
            out.push(record.event.tag());
            out.extend_from_slice(&record.seq.to_le_bytes());
            out.extend_from_slice(&record.commitment);
        }
        out
    }

    /// The committed constant a scenario test pins.
    pub fn digest(&self) -> u64 {
        digest(&self.to_bytes())
    }

    /// One node's events of one kind, in the order that node observed them.
    ///
    /// This is what a reordering assertion has to be built on: the canonical
    /// sort deliberately erases scheduling order, and `seq` is what survives it.
    pub fn in_arrival_order(&self, node: Node, event: Event) -> Vec<Record> {
        let mut records: Vec<Record> = self
            .records
            .iter()
            .copied()
            .filter(|r| r.node == node && r.event == event)
            .collect();
        records.sort_unstable_by_key(|r| r.seq);
        records
    }

    pub fn count(&self, node: Node, event: Event) -> usize {
        self.records
            .iter()
            .filter(|r| r.node == node && r.event == event)
            .count()
    }

    /// Commitments received per tick, for the partition tests: the question
    /// "did traffic stop during the partition and resume after" is a question
    /// about this map.
    pub fn receipts_by_tick(&self) -> BTreeMap<u64, usize> {
        let mut by_tick = BTreeMap::new();
        for record in self.records.iter().filter(|r| r.event == Event::Received) {
            *by_tick.entry(record.tick).or_insert(0) += 1;
        }
        by_tick
    }
}

/// FNV-1a with a splitmix64 finalisation. See the module docs for why this is
/// not BLAKE3.
pub fn digest(bytes: &[u8]) -> u64 {
    let mut acc = 0xCBF2_9CE4_8422_2325u64;
    for &byte in bytes {
        acc ^= u64::from(byte);
        acc = acc.wrapping_mul(0x1000_0000_01B3);
    }
    let mut z = acc.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
