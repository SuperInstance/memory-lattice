# memory-lattice 0.2.0 — PRE-REGISTRATION (tombstones + forget-cert interop)

Written before the first 0.2.0 test run. Baseline sources are the published
memory-lattice 0.1.0 snapshot (crates.io max version 0.1.0 at freeze time).
forget-cert 0.2.0 is the composed erasure organ (crates.io, rust-version
1.70, not yanked). No 0.2.0 test has been run. Kill tokens below are not
re-tuned after measurement.

frozen_utc: 2027-01-01T01:39:42Z

## Frozen 0.1.0 kill tokens and goldens

These stay exactly as RESULTS.md recorded them for 0.1.0. A moved golden or
a vanished negative control is a failed freeze, even if a new tombstone test
passes.

1. ACI laws over the five stage-1 seeds
   (`0x1`, `0x42`, `0xDEAD_BEEF`, `0xCAFE_BABE`, `0x5EED_1234`):
   commutativity 5/5, associativity 5/5, idempotence 5/5, all six merge
   orders 5/5. Any miss kills convergence.
2. Negative controls: `keep_self` fails commutativity; `take_theirs` fails
   commutativity; `keep_self` still passes associativity, idempotence, and
   the six-order check on seed `0x3`. The harness must still pass the real
   merge on seeds `0x1` and `0xDEAD_BEEF`.
3. Golden seed `0x6D46_5F00_1234_5678`, merge order a←b then ←c, live cells
   only:
   - merged store digest
     `200dd72ed8f5488ae7c51fac290e18687c956368108e8f9feb18ebbbb15f7c9d`
   - ledger root
     `b3deea9e965903f674633d9904de582d392d2fdd206297013575eeb0cb9be06a`
   - cell count 4, ledger length 2
4. Live-store encoding stays `MLAT` version 1 with no trailer. A store with
   no tombstoned cell encodes byte-identically to 0.1.0. The stage-1 tamper
   campaign denominator stays the live encoding length × 8; 0 misses.
5. Receipt action kinds stay `memory-merge` and `memory-merge-conflicted`.
   Merge-record magic stays `MLMRGE1`. Decode refusals for bad magic, bad
   version, short input, trailing bytes, non-canonical order, non-UTF8
   names, and degenerate edits stay typed.
6. `bare-lattice` stays mapped-not-depended. No bare-lattice dependency is
   added. MSRV stays 1.70.

## New 0.2.0 kills

K-TOMB-1. A tombstoned cell never resurrects through any merge order.

Campaign, frozen:
- 8 seeds:
  `0xA11CE001`, `0xA11CE002`, `0xA11CE003`, `0xA11CE004`,
  `0xA11CE005`, `0xA11CE006`, `0xA11CE007`, `0xA11CE008`
- 3 devices, 4 cell names
- On each seed, 2 of the 4 names are tombstoned on device A after writes.
  Devices B and C then write those same names at a strictly later logical
  time, with a different content digest, without having seen the tombstone.
- The three stores are merged in all 6 orders.
- After each order, each tombstoned name must still be tombstoned and
  `value()` must be `None`. A live digest, a missing cell, or
  `is_tombstoned() == false` is a resurrection.

Denominator: 8 seeds × 6 orders × 2 tombstoned cells = **96** checks.
Pass requires **96/96**. The test prints `resurrected/checked` and the
denominator. Any resurrection kills the tombstone claim.

Pairwise both directions are also printed: 8 seeds × 2 directions × 2
cells = 32 checks. Those 32 are supporting evidence. The kill denominator
is the 96 six-order checks.

K-TOMB-2. A forged erasure receipt on a live cell is refused. forget-cert's
own kills apply.

Campaign, frozen. A live cell holds content digest `D`. A forget-cert
store has written `D` and has not erased it. Four presentations:
1. forged logical receipt claiming erasure of `D` while the target is live
2. forged cryptographic receipt claiming erasure of `D` while the target
   is live
3. self-consistent receipt whose digest field was then tampered
4. a receipt whose `target_digest` is not the live cell's content digest

For each presentation, memory-lattice must return a refused verdict, never
`CertifiedLogical` or `CertifiedCryptographic`. `verify_erasure` on the
same receipt and store must also report `!erased()`. forget-cert's forged
logical claim on a live target remains a forget-cert refusal
(`Forged` or `NotErased`), never `ErasedLogical` or `ErasedCryptographic`.

Denominator: **4/4** refused, and **4/4** forget-cert `!erased()`. The
test prints both ratios. Any certified verdict on a live cell kills the
interop claim.

K-TOMB-3. A tombstone without its bound receipt verifies as
unreceipted-delete, never as certified erasure.

Campaign, frozen:
1. tombstone with no receipt → `UnreceiptedDelete`
2. that tombstone merged with a live writer that still holds the old
   content → still `UnreceiptedDelete`, and `value()` is `None`
3. tombstone with no bound receipt, while a valid forget-cert receipt for
   the same digest exists off to the side and is not bound onto the
   tombstone → `UnreceiptedDelete`

Denominator: **3/3** `UnreceiptedDelete`, and **0/3** certified. The test
prints both ratios. A certified verdict on any of these three kills the
receipt-binding claim.

## Verdict tokens, frozen

- `Live` — the cell is not tombstoned.
- `UnreceiptedDelete` — the cell is tombstoned and carries no bound
  erasure receipt. This is a delete. It is not certified erasure.
- `CertifiedLogical` — the cell is tombstoned, a bound receipt's
  `target_digest` matches the digest recorded at tombstone time, and
  `verify_erasure` returns `ErasedLogical`.
- `CertifiedCryptographic` — the same binding, and `verify_erasure`
  returns `ErasedCryptographic`.
- `Refused` — a presented or bound receipt does not certify: live cell,
  target mismatch, decode failure, missing erasure store, or forget-cert
  `NotErased` / `Forged`.

A bound receipt without the forget-cert store is `Refused`, never
certified. Modes do not cross-certify.

## Supporting checks, frozen as deliverables

- A receipted tombstone whose bound receipt verifies `ErasedLogical`
  against the forget-cert store returns `CertifiedLogical`. Same for
  cryptographic. These are capability checks, not a substitute for the
  three kills.
- Local `write` on a tombstoned cell is refused and does not restore
  `value()`.
- Tombstone of a missing name creates the cell so the delete propagates
  on merge.
- `MLTOMB1` trailer is present only when at least one cell is tombstoned.
  Round-trip of a tombstoned store is byte-identical.
- Transport frame convention `MLFRAM1` wraps canonical store bytes plus
  the payload SHA-256. A flipped payload byte is refused. This is a byte
  convention. It is not a network stack, and it does not add bare-lattice.
- Negative control: a fake delete that only clears the live register is
  resurrected by a later merge with a writer. The real tombstone on the
  same scenario is not. The detector is not vacuous.

## Honest limits, frozen as non-claims

- Tombstone hides the live value. It does not shred keys, wipe disks, or
  erase backups. Certified erasure is forget-cert's verdict against
  forget-cert's store.
- memory-lattice digests stay opaque. Binding compares the receipt's
  `target_digest` to the digest recorded at tombstone time. This crate
  does not re-hash content.
- `HlcWord` (weight-lattice, 20 counter bits) and `Hlc` (weight-journal,
  16 counter bits) are different packings. Raw words are not converted by
  reinterpretation.
- A 0.1.0 decoder refuses a tombstoned image as trailing bytes. Live
  images stay readable.
- `replace_cell` remains a local transplant that can break monotonicity.
- Master-seed holders of forget-cert can still re-derive content keys.
  KMS, disk, backup, and replica-media erasure stay out of scope.

## Gates, frozen

`cargo test --locked` on stable; `cargo +1.70.0 test --locked`;
`cargo +1.101.0 clippy --all-targets -- -D warnings`; `cargo fmt --check`.
`#![forbid(unsafe_code)]`. Dependencies are published registry versions of
our crates only: weight-lattice 0.1.1, tensor-region-merge 0.1.1,
receipt-ledger 0.1.0, forget-cert 0.2.0. `publish = false`. This session
does not publish.
