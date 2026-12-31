//! Two-run replay: the same fixed-seed scenario run twice produces
//! byte-identical store encodings and byte-identical ledgers, and
//! `replay_checked` re-derives the chain.

mod common;

use common::scenario;
use memory_lattice::MemoryStore;
use receipt_ledger::{replay, replay_checked};

/// The full scenario as a function of the seed, so two runs are comparable.
fn run(seed: u64) -> MemoryStore {
    let s = scenario(seed);
    let mut acc = s.a.clone();
    acc.merge(&s.b);
    acc.merge(&s.c);
    acc
}

#[test]
fn two_runs_are_byte_identical() {
    for seed in [0x1111u64, 0x2222, 0x3333] {
        let first = run(seed);
        let second = run(seed);
        assert_eq!(
            first.to_bytes(),
            second.to_bytes(),
            "seed {seed}: store encodings diverged between runs"
        );
        assert_eq!(
            first.ledger().to_bytes(),
            second.ledger().to_bytes(),
            "seed {seed}: ledgers diverged between runs"
        );
        assert_eq!(first.digest(), second.digest());
        assert_eq!(first.ledger().root(), second.ledger().root());
    }
}

#[test]
fn replay_checked_reproduces_the_ledger() {
    let store = run(0x4444);
    let events = store.merge_events();
    assert!(!events.is_empty());
    assert!(replay_checked(store.ledger(), &events).is_ok());
}

#[test]
fn replay_root_matches_the_original() {
    let store = run(0x5555);
    let events = store.merge_events();
    let rebuilt = replay(store.ledger().genesis(), &events);
    assert_eq!(rebuilt.root(), store.ledger().root());
    assert_eq!(rebuilt.to_bytes(), store.ledger().to_bytes());
}

#[test]
fn a_divergent_event_sequence_is_caught() {
    // Replay of a tampered event list must NOT reproduce the ledger: this is
    // how divergence is caught, not assumed.
    let store = run(0x6666);
    let mut events = store.merge_events();
    assert!(events.len() >= 2);
    events[1].payload_digest = [0u8; 32];
    assert!(replay_checked(store.ledger(), &events).is_err());
}
