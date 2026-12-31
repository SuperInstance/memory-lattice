//! Negative controls: a deliberately non-convergent "merge" must be caught
//! by the same law harness that passes the real merge — the detector is not
//! vacuous — and every canonical-order / framing violation of the encoding
//! must be refused with a typed error.

mod common;

use common::{
    law_associative, law_commutative, law_idempotent, law_permutations, real_merge, scenario,
    Scenario,
};
use memory_lattice::{DecodeError, MemoryStore, OrderKind};

/// Unsound control merge: keep self, discard the peer's cells. This is what
/// a naive "sync" that never joins looks like: merge(a, b) leaves a alone,
/// merge(b, a) leaves b alone, so the two directions disagree.
fn keep_self(_dst: &mut MemoryStore, _src: &MemoryStore) {}

/// Unsound control merge: a "merge" that joins the clock but replaces the
/// cells with the peer's — commutative on the clock, destructive on state.
fn take_theirs(dst: &mut MemoryStore, src: &MemoryStore) {
    for name in src.cell_names() {
        if let Some(cell) = src.cell(name) {
            dst.replace_cell(name, cell.clone());
        }
    }
}

#[test]
fn the_harness_passes_the_real_merge() {
    // The detector must be satisfied by the real merge on the same
    // scenarios, or its complaints would be meaningless.
    for seed in [0x0000_0000_0000_0001u64, 0x0000_0000_DEAD_BEEF] {
        let s = scenario(seed);
        assert!(law_commutative(&s, real_merge));
        assert!(law_associative(&s, real_merge));
        assert!(law_idempotent(&s, real_merge));
        assert!(law_permutations(&s, real_merge));
    }
}

#[test]
fn keep_self_is_caught_as_non_convergent() {
    // KILL criterion inverted: a non-convergent merge MUST fail the laws.
    let s = scenario(0x0000_0000_0000_0001);
    assert!(
        !law_commutative(&s, keep_self),
        "KILL: the harness failed to catch a non-commutative merge"
    );
}

#[test]
fn take_theirs_is_caught_as_non_convergent() {
    // Destructive overwrite: merge(a, b) = b's cells; merge(b, a) = a's
    // cells. Non-idempotent in effect and non-commutative; the harness
    // must catch it.
    let s = scenario(0x0000_0000_0000_0002);
    assert!(
        !law_commutative(&s, take_theirs),
        "KILL: the harness failed to catch a destructive merge"
    );
}

#[test]
fn the_negative_controls_fail_exactly_where_they_diverge() {
    // keep_self violates commutativity only (it is trivially associative and
    // idempotent on its own state): pin which law fires, so a future harness
    // change that silently stops checking a law is itself caught.
    let s = scenario(0x0000_0000_0000_0003);
    assert!(!law_commutative(&s, keep_self));
    assert!(law_associative(&s, keep_self));
    assert!(law_idempotent(&s, keep_self));
    assert!(law_permutations(&s, keep_self));
}

// ---------------------------------------------------------------- framing

fn header(cell_count: u64, clock: u64) -> Vec<u8> {
    let mut out = b"MLAT".to_vec();
    out.push(1);
    out.extend_from_slice(&cell_count.to_be_bytes());
    out.extend_from_slice(&clock.to_be_bytes());
    out
}

fn cell_block(name: &str, obs: &[(u64, u64, u64)], edits: &[(u64, u64, u32, u64)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(name.len() as u32).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&(obs.len() as u64).to_be_bytes());
    for (actor, count, last_seen) in obs {
        out.extend_from_slice(&actor.to_be_bytes());
        out.extend_from_slice(&count.to_be_bytes());
        out.extend_from_slice(&last_seen.to_be_bytes());
    }
    // Bottom value: zero ts, zero actor, zero digest.
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&[0u8; 32]);
    out.extend_from_slice(&(edits.len() as u64).to_be_bytes());
    for (offset, len, actor, seq) in edits {
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&[0u8; 32]);
        out.extend_from_slice(&actor.to_be_bytes());
        out.extend_from_slice(&seq.to_be_bytes());
    }
    out
}

#[test]
fn non_canonical_cell_names_are_refused() {
    let mut bytes = header(2, 0);
    bytes.extend(cell_block("b", &[], &[]));
    bytes.extend(cell_block("a", &[], &[]));
    assert!(matches!(
        MemoryStore::from_bytes(&bytes),
        Err(DecodeError::NonCanonicalOrder {
            kind: OrderKind::CellName,
            index: 1
        })
    ));
}

#[test]
fn duplicate_cell_names_are_refused() {
    let mut bytes = header(2, 0);
    bytes.extend(cell_block("a", &[], &[]));
    bytes.extend(cell_block("a", &[], &[]));
    assert!(matches!(
        MemoryStore::from_bytes(&bytes),
        Err(DecodeError::NonCanonicalOrder {
            kind: OrderKind::CellName,
            index: 1
        })
    ));
}

#[test]
fn non_canonical_observation_actors_are_refused() {
    let mut bytes = header(1, 0);
    bytes.extend(cell_block("a", &[(5, 1, 100), (3, 1, 200)], &[]));
    assert!(matches!(
        MemoryStore::from_bytes(&bytes),
        Err(DecodeError::NonCanonicalOrder {
            kind: OrderKind::ObservationActor,
            index: 1
        })
    ));
}

#[test]
fn non_canonical_lane_edits_are_refused() {
    // Edits must be in canonical cmp_key order: offset 100 before offset 0
    // is a violation.
    let mut bytes = header(1, 0);
    bytes.extend(cell_block("a", &[], &[(100, 8, 1, 1), (0, 8, 1, 2)]));
    assert!(matches!(
        MemoryStore::from_bytes(&bytes),
        Err(DecodeError::NonCanonicalOrder {
            kind: OrderKind::LaneEdit,
            index: 1
        })
    ));
}

#[test]
fn degenerate_lane_edits_are_refused() {
    let mut bytes = header(1, 0);
    bytes.extend(cell_block("a", &[], &[(0, 0, 1, 1)]));
    assert!(matches!(
        MemoryStore::from_bytes(&bytes),
        Err(DecodeError::BadEdit { index: 0 })
    ));
}

#[test]
fn a_canonical_hand_built_store_decodes() {
    // The mirror case: the same blocks in canonical order decode cleanly and
    // re-encode to the same bytes — the hand-built encoder and the crate's
    // agree.
    let mut bytes = header(2, 42);
    bytes.extend(cell_block("a", &[(1, 2, 100)], &[(0, 8, 1, 1)]));
    bytes.extend(cell_block("b", &[(2, 1, 200)], &[]));
    let store = MemoryStore::from_bytes(&bytes).unwrap();
    assert_eq!(store.cell_count(), 2);
    assert_eq!(store.to_bytes(), bytes);
}

#[test]
fn fresh_scenario_merges_are_panic_free() {
    // The harness clones and merges many times; a panic inside the real
    // merge on a fresh scenario would take the whole suite down. This is the
    // smoke pin for that.
    let s: Scenario = scenario(0x9999_8888_7777_6666);
    let mut x = s.a.clone();
    let _ = x.merge(&s.b);
    let _ = x.merge(&s.c);
    let self_copy = x.clone();
    let _ = x.merge(&self_copy);
}
