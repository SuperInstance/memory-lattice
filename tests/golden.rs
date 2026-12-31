//! Golden pins: the fixed-seed golden scenario's merged store digest and
//! ledger root, pinned so any behavioral change breaks the build.

mod common;

use common::scenario;
use memory_lattice::digest_hex;

/// The golden seed.
const GOLDEN_SEED: u64 = 0x6D46_5F00_1234_5678;

/// The merged store digest of the golden scenario (filled by
/// `cargo test --test golden print_golden -- --ignored --nocapture`).
const GOLDEN_STORE_DIGEST: &str =
    "200dd72ed8f5488ae7c51fac290e18687c956368108e8f9feb18ebbbb15f7c9d";

/// The golden ledger root after the fixed merge order.
const GOLDEN_LEDGER_ROOT: &str = "b3deea9e965903f674633d9904de582d392d2fdd206297013575eeb0cb9be06a";

/// The golden scenario: three devices, fixed-seed edits, fixed merge order.
fn golden() -> memory_lattice::MemoryStore {
    let s = scenario(GOLDEN_SEED);
    let mut acc = s.a.clone();
    acc.merge(&s.b);
    acc.merge(&s.c);
    acc
}

#[test]
fn golden_merged_store_digest() {
    let store = golden();
    assert_eq!(
        digest_hex(&store.digest()),
        GOLDEN_STORE_DIGEST,
        "the golden merged store digest changed — behavior moved"
    );
}

#[test]
fn golden_ledger_root() {
    let store = golden();
    assert_eq!(
        digest_hex(&store.ledger().root()),
        GOLDEN_LEDGER_ROOT,
        "the golden ledger root changed — receipt behavior moved"
    );
}

#[test]
fn golden_shape_is_fixed() {
    let store = golden();
    // Shape pins: the scenario's cell count, merge count and clock are part
    // of the golden fingerprint too.
    assert_eq!(store.cell_count(), 4, "golden cell count changed");
    assert_eq!(store.ledger().len(), 2, "golden merge count changed");
}

#[test]
#[ignore]
fn print_golden() {
    let store = golden();
    println!("GOLDEN_STORE_DIGEST = {}", digest_hex(&store.digest()));
    println!(
        "GOLDEN_LEDGER_ROOT = {}",
        digest_hex(&store.ledger().root())
    );
    println!("clock = {}", store.clock().raw());
    println!("encoding_bytes = {}", store.to_bytes().len());
    println!("ledger_len = {}", store.ledger().len());
    println!("--- rendered ledger ---");
    print!("{}", store.ledger().to_text());
}
