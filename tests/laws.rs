//! The join-semilattice laws over fixed-seed random edits: the CRDT
//! convergence contract of `MemoryStore::merge`.

mod common;

use common::{
    law_associative, law_commutative, law_idempotent, law_permutations, real_merge, scenario,
};

const SEEDS: [u64; 5] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_0042,
    0x0000_0000_DEAD_BEEF,
    0x0000_0000_CAFE_BABE,
    0x0000_0000_5EED_1234,
];

#[test]
fn commutativity_over_seeded_edits() {
    for seed in SEEDS {
        let s = scenario(seed);
        assert!(
            law_commutative(&s, real_merge),
            "KILL: commutativity failed at seed {seed}"
        );
    }
}

#[test]
fn associativity_over_seeded_edits() {
    for seed in SEEDS {
        let s = scenario(seed);
        assert!(
            law_associative(&s, real_merge),
            "KILL: associativity failed at seed {seed}"
        );
    }
}

#[test]
fn idempotence_over_seeded_edits() {
    for seed in SEEDS {
        let s = scenario(seed);
        assert!(
            law_idempotent(&s, real_merge),
            "KILL: idempotence failed at seed {seed}"
        );
    }
}

#[test]
fn all_six_merge_orders_converge() {
    for seed in SEEDS {
        let s = scenario(seed);
        assert!(
            law_permutations(&s, real_merge),
            "KILL: merge-order convergence failed at seed {seed}"
        );
    }
}

#[test]
fn offline_reconcile_two_devices_converge_either_order() {
    // Two stores edited independently (no shared history), then merged:
    // the same state whichever order the reconcile runs in.
    let s = scenario(0x1234_5678_9ABC_DEF0);
    let mut ab = s.a.clone();
    let mut ba = s.b.clone();
    let out_ab = ab.merge(&ba);
    let out_ba = ba.merge(&ab);
    assert_eq!(ab.to_bytes(), ba.to_bytes());
    assert_eq!(out_ab.post_digest, out_ba.post_digest);
    assert!(ab.cell_count() > 0);
}

#[test]
fn changed_cells_are_reported_and_remerge_is_quiet() {
    let s = scenario(0xAAAA_5555_BBBB_CCCC);
    let mut a = s.a.clone();
    let before = a.digest();
    let out = a.merge(&s.b);
    // Every changed cell is a real cell of the merged store.
    for name in &out.changed {
        assert!(
            a.cell(name).is_some(),
            "changed cell {name} missing post-merge"
        );
    }
    assert_ne!(out.pre_digest, out.post_digest);
    assert_eq!(out.pre_digest, before);
    // Re-merging the converged store changes nothing (idempotence, receipted).
    let out2 = a.merge(&s.b.clone());
    assert!(out2.changed.is_empty());
    assert_eq!(out2.pre_digest, out2.post_digest);
}
