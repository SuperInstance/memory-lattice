# memory-lattice

Offline-first CRDT agent memory: memory cells that auto-resolve conflicts
across devices with receipted merges. No cloud account.

Your agent's memory lives on the devices it runs on — a laptop, a phone, a
home server. Each device edits its copy independently, offline. When they
meet again, the copies have to reconcile. Most systems reconcile with a
server in the middle, or with a "last write wins" rule that quietly drops
whichever device spoke later. `memory-lattice` reconciles peer-to-peer with
a CRDT join: the merged state is the same no matter which order the devices
merge in, and every merge leaves a receipt you can audit.

## A memory cell

Each named memory entry holds three lattice fields, composed from published
CRDT crates — this crate duplicates no lattice code:

- an **Or-set of observations** (`weight-lattice::ActorCounts`): which actors
  recorded the memory, how many times, when each was last seen. Grow-only;
  an actor's observations can never be un-seen by a join.
- a **last-writer-wins register** (`weight_lattice::LwwCell`): the winning
  content digest, ordered by the total key `(logical time, actor, digest)`.
  Concurrent writes resolve deterministically — the key decides, not arrival.
- a **region-edit lane** (`tensor_region_merge::Lane`): every region write
  ever recorded. When two devices edited the same bytes with different
  content, `tensor_region_merge::merge` reports the conflict with full
  provenance — both sides, both actors, the shared span. Conflicts are data,
  never a silent resolution.

## The laws

Every field join is idempotent, commutative and associative, so for any two
store states:

```text
merge(a, b)              == merge(b, a)                    commutativity
merge(merge(a, b), c)    == merge(a, merge(b, c))          associativity
merge(a, a)              == a                              idempotence
```

hold on the merged store's canonical bytes. The test suite pins this over
fixed-seed random edits, pins a golden merged digest, and carries a negative
control: a deliberately non-convergent "merge" is caught by the same law
harness — the detector is not vacuous.

## Every merge is receipted

Each `merge` pushes one hash-chained receipt onto the store's
`receipt_ledger::Ledger`: who merged (the device label), what kind
(`memory-merge` or `memory-merge-conflicted`), the digest of the canonical
merge record — the pre/post store digests, the merged clock, exactly which
cells changed, and the conflict summaries with provenance. The ledger
verifies, localizes tampering to the exact record, and replays
byte-identically.

```rust
use memory_lattice::{Edit, HlcWord, MemoryStore};

// Two devices, edited independently and offline.
let mut laptop = MemoryStore::new("laptop");
let mut phone = MemoryStore::new("phone");

let ts0 = HlcWord::new(1_700_000_000_000, 0);
let ts1 = HlcWord::new(1_700_000_001_000, 0);

let laptop_write = Edit::new(0, 64, [0xAA; 32], 1, 1).unwrap();
laptop.write("user-prefers-dark-mode", ts0, laptop_write).unwrap();

let phone_write = Edit::new(0, 64, [0xBB; 32], 2, 1).unwrap();
phone.write("user-prefers-dark-mode", ts1, phone_write).unwrap();

// Offline reconcile: merge in either order -> the same state.
let mut a = laptop.clone();
let mut b = phone.clone();
let ab = a.merge(&b);
let ba = b.merge(&a);
assert_eq!(ab.post_digest, ba.post_digest);

// The fresher write wins deterministically; the merge is receipted.
assert_eq!(a.cell("user-prefers-dark-mode").unwrap().value(), Some([0xBB; 32]));
assert_eq!(a.ledger().len(), 1);
assert_eq!(a.merge_events()[0].payload_digest, ab.payload_digest);
```

## What this does not do

- **No delete.** A memory cell, once written, cannot be removed by a join.
  Verifiable erasure is a different organ (the forget-cert lane); tombstones
  would be a stage-2 concern here.
- **No transport.** This crate defines the merge algebra and the receipts,
  not how store bytes travel between devices.
- **Opaque digests.** The lattice compares content digests for equality;
  it never hashes or interprets content.

## Composition

Consumes published crates by version; composes their join/merge, never
duplicates it:

- `weight-lattice 0.1.1` — the join cells (Or-set, LWW register, HLC word).
- `tensor-region-merge 0.1.1` — deterministic conflict provenance.
- `receipt-ledger 0.1.0` — the receipt chain, tamper localization, replay.

`bare-lattice` is deliberately not a dependency: every published version
needs rustc 1.79 or newer, while this crate's MSRV is 1.70, so the join-cell
role is mapped onto `weight-lattice` (the same join-semilattice discipline)
without depending on it. The evidence is in `RESULTS.md`.

MSRV 1.70. `#![forbid(unsafe_code)]`. Zero third-party dependencies beyond
the three crates above. `publish = false`.
