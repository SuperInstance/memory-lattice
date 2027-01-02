# memory-lattice 0.2.0 — RESULTS (tombstones + forget-cert interop)

Date: 2027-01-01. `publish = false` at that session. Built in worktree
`/home/proart/tmp/wt-grok9-lattice` on branch
`grok/grok9-lattice-refine-20270101`. Not published in that session. Subsequently published on crates.io (max 0.2.0 at this prose correction).

PRE-REGISTRATION.md sha256
`c423a8b2f2da283a2bb0d756f2860af774af080a288321afd8a729c40f990cfb`
(frozen before the first 0.2.0 test; unchanged after the run).

Baseline is published memory-lattice 0.1.0. Live-store goldens, ACI kills,
and the 15,840-flip tamper campaign stayed put.

## Composition

- `weight-lattice 0.1.1`, `tensor-region-merge 0.1.1`, `receipt-ledger 0.1.0`
  — unchanged.
- `forget-cert 0.2.0` (by registry version): erasure receipts and
  `verify_erasure`. [measured] crates.io max version 0.2.0, rust-version
  1.70, not yanked.
- `weight-journal 0.1.2` is a dev-dependency so tests can name `Hlc`.
- Lock keeps transitive `honest-core 0.1.2`, matching the 0.1.0 lock.
  `honest-core 0.1.3` is published; this candidate does not move that pin.
- `bare-lattice` stays mapped-not-depended (MSRV 1.79 > 1.70).
- Cargo.lock sha256
  `8527d93fc4371a5402b7a2d691a0ad3b0cc1c0e3ea8b8c1ff56ce009c8a2fc07`.

## [measured] Test counts

`cargo test --locked` (stable 1.99.1): **72 passed, 0 failed, 1 ignored**.

Split: 20 unit + 6 laws + 7 conflicts + 7 receipts + 4 replay + 3 golden
(+1 ignored printer) + 11 negative + 3 kills + 8 tombstone + 3 doctests
(lib example + two README examples).

0.1.0 was 57 passed, 0 failed, 1 ignored. The added 15 are 3 unit, 3 kills,
8 tombstone, and 1 README doctest.

`cargo +1.70.0 test --locked`: **72 passed, 0 failed, 1 ignored**.
The lockfile was not moved aside. Cargo 1.70 accepted `--locked`.

`cargo +1.101.0 clippy --all-targets --locked -- -D warnings`: clean.
`cargo fmt --check`: clean.

## [measured] Frozen 0.1.0 gates

- ACI laws on the five stage-1 seeds: commutativity, associativity,
  idempotence, and all six merge orders still pass.
- `keep_self` and `take_theirs` still fail commutativity.
- Golden seed `0x6D46_5F00_1234_5678`:
  - store digest
    `200dd72ed8f5488ae7c51fac290e18687c956368108e8f9feb18ebbbb15f7c9d`
  - ledger root
    `b3deea9e965903f674633d9904de582d392d2fdd206297013575eeb0cb9be06a`
  - 4 cells, 2 merge receipts
- Live encoding stays `MLAT` version 1 with no `MLTOMB1` trailer.
- Tamper campaign: **1980 bytes × 8 = 15,840 flips, 0 missed**.

## [measured] Pre-registered kills

K-TOMB-1. Tombstoned cell never resurrects through any merge order.
`resurrected/checked = 0/96`. Pairwise supporting check `0/32`.

K-TOMB-2. Forged erasure receipt on a live cell is refused.
`refused/presented = 4/4`. forget-cert `!erased/presented = 4/4`.
The live cell stayed live.

K-TOMB-3. Tombstone without its bound receipt verifies as
unreceipted-delete. `unreceipted/cases = 3/3`. `certified/cases = 0/3`.
An unbound valid forget-cert receipt did not upgrade the verdict.

Kill status: **not triggered**.

## [measured] New capabilities

- `MemoryStore::tombstone` marks a cell deleted. Merge keeps it deleted
  even when a peer writes a later digest.
- Local `write` on a tombstoned cell returns `StoreError::Tombstoned`.
- `tombstone_receipted` binds canonical forget-cert receipt bytes when the
  receipt target matches the digest recorded at tombstone time.
- `verify_delete` returns `CertifiedLogical` or `CertifiedCryptographic`
  only when the bound receipt verifies against the forget-cert store.
  A bound receipt with no store is `Refused(StoreAbsent)`.
- A store with any tombstone appends an `MLTOMB1` trailer. Round-trip is
  byte-identical.
- `MLFRAM1` wraps canonical store bytes plus the payload SHA-256. A flipped
  payload byte is refused. This is a byte convention, not a transport.

## Disclosed API moves

These return types moved so a tombstone refusal is not reported as an edit
error. Goldens and wire codes did not move.

- `MemoryCell::write`: `Result<(), EditError>` → `Result<(), CellError>`
- `MemoryStore::write`: `Result<(), EditError>` → `Result<(), StoreError>`

`set_value` and `observe` keep their `()` signatures and ignore a
tombstoned cell. `try_set_value` and `try_observe` return the refusal.

## Blast radius

- crates.io reverse dependencies of `memory-lattice`: **0**. [measured]
- One unpublished local consumer was found at that session:
  `/home/proart/tmp/grok8-build/certain-memory-cert`, pin
  `memory-lattice = "=0.1.0"`. crates.io returned 404 for that crate name then. certain-memory-cert was subsequently published on crates.io (max 0.1.0 at this prose correction).
- Re-gate scratch copy: baseline on 0.1.0 **12/12**. A `[patch.crates-io]`
  path to this 0.2.0 candidate was unused while the pin stayed `=0.1.0`.
  After the scratch pin was set to `=0.2.0`, the patched candidate compiled
  and the suite passed **12/12**. The original consumer tree was not edited.

## Honest limits

- [measured] A tombstone hides `value()`. The canonical body still carries
  the pre-delete register so the underlying join stays convergent.
- [design] Certified erasure is forget-cert's verdict against forget-cert's
  store. This crate does not shred keys, wipe disks, or erase backups.
- [design] Digests stay opaque. Binding compares the receipt target to the
  digest recorded at tombstone time. This crate does not re-hash content.
- [design] `HlcWord` and weight-journal `Hlc` pack differently. Raw words
  are not reinterpreted.
- [inferred] A 0.1.0 decoder refuses a tombstoned image as trailing bytes.
  Live images stay readable by 0.1.0.
- [design] `replace_cell` remains a local transplant that can break
  monotonicity. The receipted merge path does not use it.
- [design] Delta/gossip, ledger anchors, 10k-scenario scale-up, HLC epoch
  policy, and a polyglot hook remain stage-2 leftovers.
- forget-cert's own limit still applies: a master-seed holder can re-derive
  content keys. KMS custody is not implemented.

## Gates

- `cargo test --locked` stable: 72 passed, 0 failed, 1 ignored.
- `cargo +1.70.0 test --locked`: 72 passed, 0 failed, 1 ignored.
- `cargo +1.101.0 clippy --all-targets --locked -- -D warnings`: clean.
- `cargo fmt --check`: clean.
- `#![forbid(unsafe_code)]`; MSRV 1.70; `publish = false` at that session; subsequently published on crates.io;
  LICENSE-MIT + LICENSE-APACHE present.
