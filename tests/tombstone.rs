//! Tombstone capability checks and the fake-delete negative control.

use forget_cert::{ErasureMode, ErasureRequest, ErasureStore, ErasureVerdict};
use memory_lattice::{
    decode_frame, encode_frame, DeleteVerdict, Edit, HlcWord, MemoryStore, StoreError,
};
use weight_journal::Hlc;

fn ts(millis: u64) -> HlcWord {
    HlcWord::new(1_700_000_000_000 + millis, 0)
}

fn write_named(store: &mut MemoryStore, name: &str, actor: u32, millis: u64, digest: [u8; 32]) {
    store
        .write(
            name,
            ts(millis),
            Edit::new(0, 32, digest, actor, 1).unwrap(),
        )
        .unwrap();
}

#[test]
fn receipted_logical_delete_certifies_against_forget_cert() {
    let target = [0xA1; 32];
    let mut erasure = ErasureStore::<16>::new([3u8; 32]);
    erasure
        .write(target, b"note", 1, Hlc::new(1000, 0).unwrap())
        .unwrap();
    let receipt = erasure
        .erase(&ErasureRequest {
            target_digest: target,
            mode: ErasureMode::Logical,
            requester: 4,
            logical_time: Hlc::new(1001, 0).unwrap(),
        })
        .unwrap();
    assert_eq!(
        forget_cert::verify_erasure(&receipt, &erasure),
        ErasureVerdict::ErasedLogical
    );

    let mut memory = MemoryStore::new("laptop");
    write_named(&mut memory, "note", 1, 1_000, target);
    memory
        .tombstone_receipted("note", 1, ts(2_000), &receipt)
        .unwrap();
    assert_eq!(memory.cell("note").unwrap().value(), None);
    assert_eq!(
        memory.verify_delete("note", Some(&erasure)),
        Some(DeleteVerdict::CertifiedLogical)
    );
    assert_eq!(
        memory.verify_delete::<16>("note", None),
        Some(DeleteVerdict::Refused(
            memory_lattice::DeleteRefuseReason::StoreAbsent
        ))
    );
}

#[test]
fn receipted_crypto_delete_certifies_against_forget_cert() {
    let target = [0xA2; 32];
    let mut erasure = ErasureStore::<16>::new([4u8; 32]);
    erasure
        .write(target, b"note", 1, Hlc::new(1000, 0).unwrap())
        .unwrap();
    let receipt = erasure
        .erase(&ErasureRequest {
            target_digest: target,
            mode: ErasureMode::Cryptographic,
            requester: 4,
            logical_time: Hlc::new(1001, 0).unwrap(),
        })
        .unwrap();

    let mut memory = MemoryStore::new("laptop");
    write_named(&mut memory, "note", 1, 1_000, target);
    memory
        .tombstone_receipted("note", 1, ts(2_000), &receipt)
        .unwrap();
    assert_eq!(
        memory.verify_delete("note", Some(&erasure)),
        Some(DeleteVerdict::CertifiedCryptographic)
    );
}

#[test]
fn local_write_on_tombstone_is_refused() {
    let mut memory = MemoryStore::new("laptop");
    write_named(&mut memory, "note", 1, 1_000, [0x11; 32]);
    memory.tombstone("note", 1, ts(2_000));
    let err = memory
        .write(
            "note",
            ts(3_000),
            Edit::new(0, 32, [0x22; 32], 2, 1).unwrap(),
        )
        .unwrap_err();
    assert_eq!(err, StoreError::Tombstoned);
    assert_eq!(memory.cell("note").unwrap().value(), None);
    assert!(memory.cell_mut("note").is_none());
}

#[test]
fn tombstone_of_missing_name_propagates() {
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    a.tombstone("ghost", 1, ts(1_000));
    write_named(&mut b, "ghost", 2, 9_000, [0xBB; 32]);
    b.merge(&a);
    let cell = b.cell("ghost").unwrap();
    assert!(cell.is_tombstoned());
    assert_eq!(cell.value(), None);
}

#[test]
fn tombstoned_store_round_trips_and_live_store_has_no_trailer() {
    let mut live = MemoryStore::new("laptop");
    write_named(&mut live, "note", 1, 1_000, [0x11; 32]);
    let live_bytes = live.to_bytes();
    assert!(!live_bytes.windows(7).any(|w| w == b"MLTOMB1"));
    assert_eq!(
        MemoryStore::from_bytes(&live_bytes).unwrap().to_bytes(),
        live_bytes
    );

    let mut dead = live.clone();
    dead.tombstone("note", 1, ts(2_000));
    let dead_bytes = dead.to_bytes();
    assert!(dead_bytes.windows(7).any(|w| w == b"MLTOMB1"));
    let back = MemoryStore::from_bytes(&dead_bytes).unwrap();
    assert_eq!(back.to_bytes(), dead_bytes);
    assert!(back.cell("note").unwrap().is_tombstoned());
    assert_eq!(back.cell("note").unwrap().value(), None);
}

#[test]
fn fake_register_clear_is_resurrected_real_tombstone_is_not() {
    // Negative control: clearing the live register is not a tombstone.
    // A later merge with a writer restores the value. The real tombstone
    // on the same scenario does not.
    let mut fake = MemoryStore::new("laptop");
    write_named(&mut fake, "note", 1, 1_000, [0x11; 32]);
    let cleared = memory_lattice::MemoryCell::new("note");
    fake.replace_cell("note", cleared);

    let mut writer = MemoryStore::new("phone");
    write_named(&mut writer, "note", 2, 9_000, [0x22; 32]);

    let mut fake_merged = fake.clone();
    fake_merged.merge(&writer);
    assert_eq!(
        fake_merged.cell("note").unwrap().value(),
        Some([0x22; 32]),
        "fake delete must be resurrectable, or the control is vacuous"
    );

    let mut real = MemoryStore::new("laptop");
    write_named(&mut real, "note", 1, 1_000, [0x11; 32]);
    real.tombstone("note", 1, ts(2_000));
    real.merge(&writer);
    assert!(real.cell("note").unwrap().is_tombstoned());
    assert_eq!(real.cell("note").unwrap().value(), None);
}

#[test]
fn frame_convention_round_trips_store_bytes() {
    let mut store = MemoryStore::new("laptop");
    write_named(&mut store, "note", 1, 1_000, [0x11; 32]);
    store.tombstone("note", 1, ts(2_000));
    let frame = encode_frame(&store.to_bytes());
    let payload = decode_frame(&frame).unwrap();
    let back = MemoryStore::from_bytes(payload).unwrap();
    assert_eq!(back.to_bytes(), store.to_bytes());
}

#[test]
fn bind_refuses_target_mismatch() {
    let target = [0xA1; 32];
    let mut erasure = ErasureStore::<16>::new([3u8; 32]);
    erasure
        .write(target, b"note", 1, Hlc::new(1000, 0).unwrap())
        .unwrap();
    let receipt = erasure
        .erase(&ErasureRequest {
            target_digest: target,
            mode: ErasureMode::Logical,
            requester: 4,
            logical_time: Hlc::new(1001, 0).unwrap(),
        })
        .unwrap();
    let mut memory = MemoryStore::new("laptop");
    write_named(&mut memory, "note", 1, 1_000, [0xFF; 32]);
    let err = memory
        .tombstone_receipted("note", 1, ts(2_000), &receipt)
        .unwrap_err();
    assert_eq!(err, StoreError::TargetMismatch);
    assert!(!memory.cell("note").unwrap().is_tombstoned());
}
