//! Pre-registered 0.2.0 kills. Denominators are printed. Tokens match
//! PRE-REGISTRATION.md and are not retuned here.

mod common;

use common::Rng;
use forget_cert::{
    verify_erasure, ErasureMode, ErasureReceipt, ErasureRequest, ErasureStore, ErasureVerdict,
    ErasureWitness,
};
use memory_lattice::{DeleteRefuseReason, DeleteVerdict, Edit, HlcWord, MemoryStore};
use weight_journal::{Hlc, GENESIS_HASH};

const SEEDS: [u64; 8] = [
    0xA11C_E001,
    0xA11C_E002,
    0xA11C_E003,
    0xA11C_E004,
    0xA11C_E005,
    0xA11C_E006,
    0xA11C_E007,
    0xA11C_E008,
];

const NAMES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

fn ts(millis: u64) -> HlcWord {
    HlcWord::new(1_700_000_000_000 + millis, 0)
}

fn write_named(store: &mut MemoryStore, name: &str, actor: u32, millis: u64, digest: [u8; 32]) {
    let edit = Edit::new(0, 32, digest, actor, 1).unwrap();
    store.write(name, ts(millis), edit).unwrap();
}

/// Two names tombstoned on A; B and C later rewrite those names.
fn resurrection_scenario(seed: u64) -> (MemoryStore, MemoryStore, MemoryStore, [&'static str; 2]) {
    let mut rng = Rng::new(seed);
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    let mut c = MemoryStore::new("home-server");
    for (i, name) in NAMES.iter().enumerate() {
        write_named(&mut a, name, 1, 1_000 + i as u64, rng.digest());
        write_named(&mut b, name, 2, 1_100 + i as u64, rng.digest());
        write_named(&mut c, name, 3, 1_200 + i as u64, rng.digest());
    }
    let i0 = (seed as usize) % NAMES.len();
    let i1 = (i0 + 1) % NAMES.len();
    let doomed = [NAMES[i0], NAMES[i1]];
    a.tombstone(doomed[0], 1, ts(5_000));
    a.tombstone(doomed[1], 1, ts(5_001));
    // Later live writes that would win LWW if the tombstone did not.
    write_named(&mut b, doomed[0], 2, 9_000, [0xB0; 32]);
    write_named(&mut b, doomed[1], 2, 9_001, [0xB1; 32]);
    write_named(&mut c, doomed[0], 3, 9_100, [0xC0; 32]);
    write_named(&mut c, doomed[1], 3, 9_101, [0xC1; 32]);
    (a, b, c, doomed)
}

fn merge_order(stores: [&MemoryStore; 3], order: [usize; 3]) -> MemoryStore {
    let mut acc = MemoryStore::new("reconciler");
    for idx in order {
        acc.merge(stores[idx]);
    }
    acc
}

#[test]
fn k_tomb_1_tombstone_never_resurrects_across_merge_orders() {
    let orders = [
        [0usize, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut checked = 0u64;
    let mut resurrected = 0u64;
    let mut pair_checked = 0u64;
    let mut pair_resurrected = 0u64;

    for seed in SEEDS {
        let (a, b, c, doomed) = resurrection_scenario(seed);
        let stores = [&a, &b, &c];
        for order in orders {
            let merged = merge_order(stores, order);
            for name in doomed {
                checked += 1;
                let cell = merged.cell(name);
                let dead = cell
                    .map(|cell| cell.is_tombstoned() && cell.value().is_none())
                    .unwrap_or(false);
                if !dead {
                    resurrected += 1;
                }
            }
        }
        for (left, right) in [(&a, &b), (&b, &a)] {
            let mut merged = left.clone();
            merged.merge(right);
            for name in doomed {
                pair_checked += 1;
                let cell = merged.cell(name);
                let dead = cell
                    .map(|cell| cell.is_tombstoned() && cell.value().is_none())
                    .unwrap_or(false);
                if !dead {
                    pair_resurrected += 1;
                }
            }
        }
    }

    println!(
        "K-TOMB-1 resurrected/checked = {resurrected}/{checked} (denominator {checked}; frozen 96)"
    );
    println!(
        "K-TOMB-1 pairwise resurrected/checked = {pair_resurrected}/{pair_checked} (denominator {pair_checked})"
    );
    assert_eq!(checked, 96, "KILL: resurrection denominator moved");
    assert_eq!(
        resurrected, 0,
        "KILL: {resurrected}/{checked} tombstoned cells resurrected"
    );
    assert_eq!(pair_checked, 32);
    assert_eq!(pair_resurrected, 0);
}

fn live_forget_store(target: [u8; 32]) -> ErasureStore<16> {
    let mut store = ErasureStore::new([7u8; 32]);
    store
        .write(target, b"live-memory", 1, Hlc::new(1000, 0).unwrap())
        .unwrap();
    store
}

fn forged_logical(store: &ErasureStore<16>, target: [u8; 32]) -> ErasureReceipt {
    let forged = ErasureReceipt {
        mode: ErasureMode::Logical,
        target_digest: target,
        requester: 5,
        logical_time: Hlc::new(1001, 0).unwrap(),
        pre_root: GENESIS_HASH,
        post_root: store.head_hash(),
        witness: ErasureWitness::LogicalTombstone {
            tombstone_index: 0,
            tombstone_hash: store.chain().get(0).unwrap().hash,
        },
        receipt_digest: [0; 32],
    };
    ErasureReceipt {
        receipt_digest: forged.digest(),
        ..forged
    }
}

fn forged_crypto(store: &ErasureStore<16>, target: [u8; 32]) -> ErasureReceipt {
    let forged = ErasureReceipt {
        mode: ErasureMode::Cryptographic,
        target_digest: target,
        requester: 5,
        logical_time: Hlc::new(1001, 0).unwrap(),
        pre_root: GENESIS_HASH,
        post_root: store.head_hash(),
        witness: ErasureWitness::KeyShred {
            shred_index: 0,
            shred_hash: store.chain().get(0).unwrap().hash,
            key_commitment: [0x11; 32],
            archive_digest: [0x22; 32],
        },
        receipt_digest: [0; 32],
    };
    ErasureReceipt {
        receipt_digest: forged.digest(),
        ..forged
    }
}

#[test]
fn k_tomb_2_forged_receipt_on_live_cell_is_refused() {
    let target = [0xD1; 32];
    let other = [0xD2; 32];
    let erasure = live_forget_store(target);
    let mut memory = MemoryStore::new("laptop");
    write_named(&mut memory, "secret", 1, 1_000, target);

    let mut tampered = forged_logical(&erasure, target);
    tampered.receipt_digest[0] ^= 0xff;

    let presentations = [
        forged_logical(&erasure, target),
        forged_crypto(&erasure, target),
        tampered,
        forged_logical(&erasure, other),
    ];

    let mut refused = 0u64;
    let mut forget_refused = 0u64;
    let denom = presentations.len() as u64;
    for receipt in &presentations {
        let verdict = memory
            .verify_presented("secret", receipt, &erasure)
            .expect("live cell exists");
        if matches!(verdict, DeleteVerdict::Refused(_)) && !verdict.certified() {
            refused += 1;
        }
        let forget = verify_erasure(receipt, &erasure);
        if !forget.erased() {
            forget_refused += 1;
        }
        assert!(
            !matches!(
                forget,
                ErasureVerdict::ErasedLogical | ErasureVerdict::ErasedCryptographic
            ),
            "KILL: forget-cert certified a live-target forgery: {forget:?}"
        );
    }

    println!("K-TOMB-2 refused/presented = {refused}/{denom}");
    println!("K-TOMB-2 forget-cert !erased/presented = {forget_refused}/{denom}");
    assert_eq!(refused, 4, "KILL: forged live receipt was not refused");
    assert_eq!(forget_refused, 4, "KILL: forget-cert erased a live forgery");
    assert_eq!(
        memory.cell("secret").unwrap().value(),
        Some(target),
        "live cell must stay live"
    );
    assert_eq!(
        memory.verify_presented("secret", &presentations[0], &erasure),
        Some(DeleteVerdict::Refused(DeleteRefuseReason::LiveCell))
    );
}

#[test]
fn k_tomb_3_unreceipted_tombstone_is_never_certified() {
    let target = [0xE1; 32];
    let mut erasure = ErasureStore::<16>::new([9u8; 32]);
    erasure
        .write(target, b"side-receipt", 1, Hlc::new(1000, 0).unwrap())
        .unwrap();
    let side = erasure
        .erase(&ErasureRequest {
            target_digest: target,
            mode: ErasureMode::Logical,
            requester: 2,
            logical_time: Hlc::new(1001, 0).unwrap(),
        })
        .unwrap();
    assert_eq!(
        verify_erasure(&side, &erasure),
        ErasureVerdict::ErasedLogical
    );

    let mut cases = 0u64;
    let mut unreceipted = 0u64;
    let mut certified = 0u64;

    // 1. tombstone with no receipt
    let mut a = MemoryStore::new("laptop");
    write_named(&mut a, "secret", 1, 1_000, target);
    a.tombstone("secret", 1, ts(2_000));
    cases += 1;
    match a.verify_delete("secret", Some(&erasure)) {
        Some(DeleteVerdict::UnreceiptedDelete) => unreceipted += 1,
        Some(v) if v.certified() => certified += 1,
        other => panic!("case 1: {other:?}"),
    }

    // 2. merge with a live writer
    let mut b = MemoryStore::new("phone");
    write_named(&mut b, "secret", 2, 9_000, [0xBB; 32]);
    a.merge(&b);
    cases += 1;
    let cell = a.cell("secret").unwrap();
    assert!(cell.is_tombstoned());
    assert_eq!(cell.value(), None);
    match a.verify_delete("secret", Some(&erasure)) {
        Some(DeleteVerdict::UnreceiptedDelete) => unreceipted += 1,
        Some(v) if v.certified() => certified += 1,
        other => panic!("case 2: {other:?}"),
    }

    // 3. valid receipt exists off to the side, not bound; presenting it
    // does not upgrade the verdict.
    cases += 1;
    match a.verify_presented("secret", &side, &erasure) {
        Some(DeleteVerdict::UnreceiptedDelete) => unreceipted += 1,
        Some(v) if v.certified() => certified += 1,
        other => panic!("case 3: {other:?}"),
    }

    println!("K-TOMB-3 unreceipted/cases = {unreceipted}/{cases}");
    println!("K-TOMB-3 certified/cases = {certified}/{cases}");
    assert_eq!(cases, 3);
    assert_eq!(unreceipted, 3, "KILL: unreceipted delete was not reported");
    assert_eq!(
        certified, 0,
        "KILL: unreceipted delete verified as certified"
    );
}
