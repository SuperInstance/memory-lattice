//! Merge receipting: every merge is receipted, the receipt covers the
//! merge record, the ledger verifies, and tampering is localized to the
//! exact record.

mod common;

use common::scenario;
use memory_lattice::{
    digest_hex, Edit, HlcWord, MemoryStore, Verdict, VerifyFault, ACTION_CLEAN, ACTION_CONFLICTED,
};
use receipt_ledger::{payload_sha256, Outcome};

fn ts(millis: u64) -> HlcWord {
    HlcWord::new(1_700_000_000_000 + millis, 0)
}

fn seeded_store(device: &'static str, actor: u32, edits: u64) -> MemoryStore {
    let mut s = MemoryStore::new(device);
    let mut rng = common::Rng::new(0xF00D + edits);
    for i in 0..edits {
        let name = common::CELL_NAMES[(rng.next_u64() % common::CELL_NAMES.len() as u64) as usize];
        let edit = Edit::new(
            rng.below(128),
            1 + rng.below(32),
            rng.digest(),
            actor,
            i + 1,
        )
        .unwrap();
        s.write(name, ts(i * 100), edit).unwrap();
    }
    s
}

#[test]
fn every_merge_pushes_exactly_one_receipt() {
    let s = scenario(0x0000_0000_1111_2222);
    let mut a = s.a.clone();
    assert_eq!(a.ledger().len(), 0);
    a.merge(&s.b);
    assert_eq!(a.ledger().len(), 1);
    let out2 = a.merge(&s.c);
    assert_eq!(a.ledger().len(), 2);
    assert_eq!(a.ledger().root(), out2.head);
}

#[test]
fn receipt_fields_record_the_merge() {
    let s = scenario(0x0000_0000_3333_4444);
    let mut a = s.a.clone();
    let out = a.merge(&s.b);
    let receipt = a.merge_events()[0];
    assert_eq!(receipt.actor, "laptop");
    assert_eq!(
        receipt.action_kind,
        if out.conflicts.is_empty() {
            ACTION_CLEAN
        } else {
            ACTION_CONFLICTED
        }
    );
    assert_eq!(receipt.verdict, Verdict::Accept);
    assert_eq!(receipt.timestamp_logical, a.clock().raw());
    assert_eq!(receipt.payload_digest, out.payload_digest);
    assert_eq!(receipt.seq, 0);
}

#[test]
fn payload_digest_covers_the_canonical_merge_record() {
    let s = scenario(0x0000_0000_5555_6666);
    let mut a = s.a.clone();
    let out = a.merge(&s.b);
    // The receipt's payload digest is the SHA-256 of the merge record, and
    // the record names the pre/post digests and the changed cells.
    assert_eq!(payload_sha256(&out.record), out.payload_digest);
    assert_eq!(&out.record[..7], b"MLMRGE1");
    assert_eq!(out.record[7..39], out.pre_digest);
    assert_eq!(out.record[39..71], out.post_digest);
    for name in &out.changed {
        let needle = name.as_bytes();
        assert!(
            out.record.windows(needle.len()).any(|w| w == needle),
            "changed cell {name} not named in the merge record"
        );
    }
}

#[test]
fn ledger_verifies_and_unanchored_is_reported_as_such() {
    let s = scenario(0x0000_0000_7777_8888);
    let mut a = s.a.clone();
    a.merge(&s.b);
    a.merge(&s.c);
    // Without an anchor: internally consistent only — reported as such.
    assert!(matches!(
        a.ledger().verify(None),
        Ok(Outcome::Unanchored { .. })
    ));
    // With an anchor read out of band: the full check passes.
    let anchor = a.ledger().anchor();
    assert!(matches!(
        a.ledger().verify(Some(&anchor)),
        Ok(Outcome::Anchored { .. })
    ));
}

#[test]
fn tampering_is_localized_to_the_exact_record() {
    let s = scenario(0x0000_0000_9999_AAAA);
    let mut a = s.a.clone();
    a.merge(&s.b);
    a.merge(&s.c);
    a.merge(&s.b);
    assert_eq!(a.ledger().len(), 3);

    // Tamper with the middle record's payload digest.
    a.ledger_mut().get_mut(1).unwrap().receipt.payload_digest = [0u8; 32];
    match a.ledger().verify(None) {
        Err(VerifyFault::Record { index, .. }) => assert_eq!(index, 1),
        other => panic!("KILL: tamper not localized to record 1: {other:?}"),
    }
}

#[test]
fn store_bytes_tamper_changes_the_digest_or_is_refused() {
    let s = scenario(0x0000_0000_BBBB_CCCC);
    let mut a = s.a.clone();
    a.merge(&s.b);
    let bytes = a.to_bytes();
    let digest = a.digest();
    // Every single-bit flip of the canonical encoding must either be refused
    // by the decoder or yield a different store digest. Nothing slips through.
    let mut missed = 0u64;
    for byte in 0..bytes.len() {
        for bit in 0..8 {
            let mut flipped = bytes.clone();
            flipped[byte] ^= 1u8 << bit;
            if let Ok(store) = MemoryStore::from_bytes(&flipped) {
                if store.digest() == digest {
                    missed += 1;
                }
            }
        }
    }
    println!(
        "[tamper] campaign: {} bytes x 8 bits = {} flips, {} missed",
        bytes.len(),
        bytes.len() * 8,
        missed
    );
    assert_eq!(
        missed, 0,
        "KILL: {missed} bit flips slipped through undetected"
    );
}

#[test]
fn golden_digest_hex_is_stable() {
    // Sanity: digest_hex renders 64 hex chars.
    let s = seeded_store("laptop", 1, 3);
    let h = digest_hex(&s.digest());
    assert_eq!(h.len(), 64);
    assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
}
