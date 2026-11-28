//! Descriptor tests: canonical encoding round trip, rejection of every
//! malformed, non-canonical or unknown-version input, and the hash. Under the
//! float ban like the code.

use super::{
    BlendProfile, ChunkDescriptor, ChunkId, DESCRIPTOR_VERSION, DescriptorError, MAX_ORIGIN_M,
    MAX_PARAMS_LEN, StackId,
};
use crate::density::{ParamsError, REFERENCE_STACK, ReferenceParams};
use std::vec;
use std::vec::Vec;

const P: i64 = 4 * 1024;

fn params() -> Vec<u8> {
    ReferenceParams::reference([P, P]).encode()
}

fn descriptor() -> ChunkDescriptor {
    ChunkDescriptor::new(
        ChunkId(0x0123_4567_89AB_CDEF),
        [-1024, -512, 2048],
        0xFEDC_BA98_7654_3210,
        REFERENCE_STACK,
        params(),
    )
    .unwrap()
}

#[test]
fn round_trips_with_the_documented_layout() {
    let d = descriptor();
    let enc = d.encode();
    assert_eq!(enc.len(), 50 + 101);
    assert_eq!(enc[0], DESCRIPTOR_VERSION);
    assert_eq!(enc[1..9], 0x0123_4567_89AB_CDEFu64.to_le_bytes());
    assert_eq!(enc[9..17], (-1024i64).to_le_bytes());
    assert_eq!(enc[17..25], (-512i64).to_le_bytes());
    assert_eq!(enc[25..33], 2048i64.to_le_bytes());
    assert_eq!(enc[33..41], 0xFEDC_BA98_7654_3210u64.to_le_bytes());
    assert_eq!(enc[41..45], 1u32.to_le_bytes());
    assert_eq!(enc[45], 0, "blend None");
    assert_eq!(enc[46..50], 101u32.to_le_bytes());
    assert_eq!(enc[50..], params()[..]);
    let back = ChunkDescriptor::decode(&enc).unwrap();
    assert_eq!(back, d);
    assert_eq!(back.encode(), enc);
    assert_eq!(back.blend(), BlendProfile::None);
    assert_eq!(back.id(), ChunkId(0x0123_4567_89AB_CDEF));
    assert_eq!(back.gen_origin(), [-1024, -512, 2048]);
    assert_eq!(back.gen_seed(), 0xFEDC_BA98_7654_3210);
    assert_eq!(back.stack(), REFERENCE_STACK);
}

#[test]
fn refuses_malformed_and_unknown_input() {
    let enc = descriptor().encode();
    let decode = ChunkDescriptor::decode;
    assert_eq!(decode(&[]), Err(DescriptorError::Truncated));
    // Every proper prefix.
    for n in 1..enc.len() {
        assert_eq!(decode(&enc[..n]), Err(DescriptorError::Truncated), "{n}");
    }
    let with = |at: usize, v: u8| {
        let mut e = enc.clone();
        e[at] = v;
        decode(&e)
    };
    assert_eq!(with(0, 0), Err(DescriptorError::UnknownVersion(0)));
    assert_eq!(with(0, 2), Err(DescriptorError::UnknownVersion(2)));
    assert_eq!(with(45, 1), Err(DescriptorError::UnknownBlendProfile(1)));
    assert_eq!(with(41, 0), Err(DescriptorError::UnknownStack(StackId(0))));
    assert_eq!(with(41, 2), Err(DescriptorError::UnknownStack(StackId(2))));
    // A params byte the stack refuses (its version byte).
    assert_eq!(
        with(50, 9),
        Err(DescriptorError::Params(ParamsError::UnknownVersion(9)))
    );
    // Origin beyond 2^32 on each axis.
    for at in [13, 21, 29] {
        assert_eq!(with(at, 1), Err(DescriptorError::OriginOutOfRange), "{at}");
    }
    let mut e = enc.clone();
    e.push(0);
    assert_eq!(decode(&e), Err(DescriptorError::TrailingBytes));
    // A params length past the limit, and one past the end.
    let mut e = enc.clone();
    e[46..50].copy_from_slice(&(MAX_PARAMS_LEN as u32 + 1).to_le_bytes());
    assert_eq!(decode(&e), Err(DescriptorError::ParamsTooLong));
    let mut e = enc.clone();
    e[46..50].copy_from_slice(&102u32.to_le_bytes());
    assert_eq!(decode(&e), Err(DescriptorError::Truncated));
    // A shorter declared length leaves bytes over, or cuts the params.
    let mut e = enc.clone();
    e[46..50].copy_from_slice(&100u32.to_le_bytes());
    assert_eq!(decode(&e), Err(DescriptorError::TrailingBytes));
    // Single-bit flips anywhere either fail or decode to a descriptor whose
    // encoding is exactly the flipped bytes (never a lenient reading).
    for at in 0..enc.len() {
        for bit in 0..8 {
            let mut e = enc.clone();
            e[at] ^= 1 << bit;
            if let Ok(d) = decode(&e) {
                assert_eq!(d.encode(), e, "byte {at} bit {bit}");
            }
        }
    }
}

#[test]
fn construction_checks_the_same_rules() {
    let new = |origin: [i64; 3], stack: StackId, params: Vec<u8>| {
        ChunkDescriptor::new(ChunkId(1), origin, 0, stack, params)
    };
    assert!(new([MAX_ORIGIN_M, -MAX_ORIGIN_M, 0], REFERENCE_STACK, params()).is_ok());
    assert_eq!(
        new([MAX_ORIGIN_M + 1, 0, 0], REFERENCE_STACK, params()),
        Err(DescriptorError::OriginOutOfRange)
    );
    assert_eq!(
        new([0, i64::MIN, 0], REFERENCE_STACK, params()),
        Err(DescriptorError::OriginOutOfRange)
    );
    assert_eq!(
        new([0; 3], StackId(7), params()),
        Err(DescriptorError::UnknownStack(StackId(7)))
    );
    assert_eq!(
        new([0; 3], REFERENCE_STACK, vec![0; MAX_PARAMS_LEN + 1]),
        Err(DescriptorError::ParamsTooLong)
    );
    assert_eq!(
        new([0; 3], REFERENCE_STACK, Vec::new()),
        Err(DescriptorError::Params(ParamsError::BadLength))
    );
}

#[test]
fn hash_binds_every_field() {
    let d = descriptor();
    let h = d.hash();
    assert_eq!(h, ChunkDescriptor::decode(&d.encode()).unwrap().hash());
    let variants = [
        ChunkDescriptor::new(
            ChunkId(2),
            d.gen_origin(),
            d.gen_seed(),
            REFERENCE_STACK,
            params(),
        ),
        ChunkDescriptor::new(
            d.id(),
            [0, -512, 2048],
            d.gen_seed(),
            REFERENCE_STACK,
            params(),
        ),
        ChunkDescriptor::new(d.id(), d.gen_origin(), 1, REFERENCE_STACK, params()),
        ChunkDescriptor::new(
            d.id(),
            d.gen_origin(),
            d.gen_seed(),
            REFERENCE_STACK,
            ReferenceParams::reference([P, 2 * P]).encode(),
        ),
    ];
    for v in variants {
        assert_ne!(v.unwrap().hash(), h);
    }
    // Domain-separated: not the bare BLAKE3 of the encoding.
    assert_ne!(h, *blake3::hash(&d.encode()).as_bytes());
}
