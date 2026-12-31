//! Concurrent-edit conflict resolution: deterministic, provenance-carrying,
//! and order-independent.

mod common;

use common::{Rng, BASE_MILLIS};
use memory_lattice::{digest_hex, Edit, HlcWord, MemoryStore};

fn ts(millis: u64) -> HlcWord {
    HlcWord::new(BASE_MILLIS + millis, 0)
}

/// Two devices write the same region with different content at the same
/// logical time: a genuine concurrent conflict.
fn conflicting_pair() -> (MemoryStore, MemoryStore) {
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    let e_a = Edit::new(0, 64, [0xAA; 32], 1, 1).unwrap();
    let e_b = Edit::new(0, 64, [0xBB; 32], 2, 1).unwrap();
    a.write("fact", ts(1_000), e_a).unwrap();
    b.write("fact", ts(1_000), e_b).unwrap();
    (a, b)
}

#[test]
fn concurrent_conflict_reports_identically_in_both_directions() {
    let (a, b) = conflicting_pair();
    let out_ab = a.clone().merge(&b);
    let out_ba = b.clone().merge(&a);

    assert_eq!(out_ab.conflicts.len(), 1);
    assert_eq!(out_ba.conflicts.len(), 1);
    assert_eq!(out_ab.conflicts[0].cell, "fact");
    // The tensor-region-merge outcomes are equal: same conflicts, same
    // applied regions, same provenance — whichever direction asks.
    assert_eq!(out_ab.conflicts[0].result, out_ba.conflicts[0].result);
    // And the stores converge regardless of direction.
    assert_eq!(
        a.clone().merge(&b).post_digest,
        b.clone().merge(&a).post_digest
    );
}

#[test]
fn conflict_provenance_names_both_actors() {
    let (a, b) = conflicting_pair();
    let out = a.clone().merge(&b);
    let report = &out.conflicts[0].result;
    let conflicts = report.conflicts();
    assert_eq!(conflicts.len(), 1);
    let c = &conflicts[0];
    // Actor 1 wrote [AA], actor 2 wrote [BB]: the two sides of the conflict
    // are exactly those actors, and both carry provenance.
    let mut side_actors = [c.left.actor, c.right.actor];
    side_actors.sort_unstable();
    assert_eq!(side_actors, [1, 2]);
    assert!(!c.left_provenance.is_empty() && !c.right_provenance.is_empty());
    assert_ne!(c.left.value_digest, c.right.value_digest);
}

#[test]
fn winner_is_deterministic_by_the_total_key() {
    // Same timestamp, different actors: the actor id breaks the tie, so the
    // winner does not depend on merge order.
    let (a, b) = conflicting_pair();
    let merged_ab = {
        let mut s = a.clone();
        s.merge(&b);
        s
    };
    let merged_ba = {
        let mut s = b.clone();
        s.merge(&a);
        s
    };
    let wa = merged_ab.cell("fact").unwrap().winner().unwrap();
    let wb = merged_ba.cell("fact").unwrap().winner().unwrap();
    assert_eq!(wa, wb);
    // Actor 2 outranks actor 1 at equal ts: [BB] wins both ways.
    assert_eq!(wa.1, 2);
    assert_eq!(wa.2, [0xBB; 32]);
}

#[test]
fn fresher_write_wins_regardless_of_order() {
    let mut old = MemoryStore::new("laptop");
    let mut fresh = MemoryStore::new("phone");
    let e_old = Edit::new(0, 32, [0x11; 32], 1, 1).unwrap();
    let e_new = Edit::new(0, 32, [0x22; 32], 2, 1).unwrap();
    old.write("fact", ts(1_000), e_old).unwrap();
    fresh.write("fact", ts(9_000), e_new).unwrap();

    let mut m1 = old.clone();
    m1.merge(&fresh);
    let mut m2 = fresh.clone();
    m2.merge(&old);
    assert_eq!(m1.cell("fact").unwrap().value(), Some([0x22; 32]));
    assert_eq!(m2.cell("fact").unwrap().value(), Some([0x22; 32]));
    assert_eq!(m1.to_bytes(), m2.to_bytes());
}

#[test]
fn non_overlapping_edits_combine_without_conflict() {
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    let e_a = Edit::new(0, 64, [0xAA; 32], 1, 1).unwrap();
    let e_b = Edit::new(64, 64, [0xBB; 32], 2, 1).unwrap();
    a.write("fact", ts(1_000), e_a).unwrap();
    b.write("fact", ts(1_000), e_b).unwrap();

    let mut merged = a.clone();
    let out = merged.merge(&b);
    assert!(
        out.conflicts.is_empty(),
        "disjoint regions must not conflict"
    );
    assert_eq!(out.changed, vec!["fact".to_string()]);
    // Both edits survive in the merged lane.
    let cell = merged.cell("fact").unwrap();
    assert_eq!(cell.lane().len(), 2);
}

#[test]
fn identical_concurrent_edits_dedup_without_conflict() {
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    let e = Edit::new(0, 64, [0xAA; 32], 1, 1).unwrap();
    a.write("fact", ts(1_000), e).unwrap();
    b.write("fact", ts(1_000), e).unwrap();

    let out = a.clone().merge(&b);
    assert!(
        out.conflicts.is_empty(),
        "identical edits dedup, not conflict"
    );
    let cell = a.cell("fact").unwrap();
    assert_eq!(cell.lane().len(), 1, "the duplicate edit collapses to one");
}

#[test]
fn seeded_scenarios_keep_conflicts_deterministic() {
    // Over 20 seeded scenarios: every conflict report must be identical in
    // both merge directions.
    for seed in 0..20u64 {
        let mut rng = Rng::new(seed);
        let mut a = MemoryStore::new("laptop");
        let mut b = MemoryStore::new("phone");
        for i in 0..6 {
            let off = rng.below(64);
            let len = 1 + rng.below(16);
            let ea = Edit::new(off, len, rng.digest(), 1, i + 1).unwrap();
            let eb = Edit::new(off, len, rng.digest(), 2, i + 1).unwrap();
            a.write("fact", ts(i * 100), ea).unwrap();
            b.write("fact", ts(i * 100), eb).unwrap();
        }
        let out_ab = a.clone().merge(&b);
        let out_ba = b.clone().merge(&a);
        assert_eq!(
            digest_hex(&out_ab.post_digest),
            digest_hex(&out_ba.post_digest),
            "seed {seed}: post-merge digests diverged"
        );
        assert_eq!(
            out_ab
                .conflicts
                .iter()
                .map(|c| &c.result)
                .collect::<Vec<_>>(),
            out_ba
                .conflicts
                .iter()
                .map(|c| &c.result)
                .collect::<Vec<_>>(),
            "seed {seed}: conflict provenance diverged"
        );
    }
}
