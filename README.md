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

Each named memory entry holds lattice fields, composed from published
crates — this crate duplicates no lattice code:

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
- a **tombstone set**: a grow-only mark that the cell was deleted. Join is
  set union. Once the set is non-empty, merge never brings the live value
  back.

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

## Delete is a tombstone, not a silent drop

`tombstone` marks a cell deleted. A later write on a replica that has not
yet seen the tombstone can still happen locally; when the replicas merge,
the tombstone wins and `value()` stays `None`. A local write on a cell that
is already tombstoned is refused.

```rust
use memory_lattice::{DeleteVerdict, Edit, HlcWord, MemoryStore};

let mut laptop = MemoryStore::new("laptop");
let ts = HlcWord::new(1_700_000_000_000, 0);
laptop
    .write("draft", ts, Edit::new(0, 16, [0x11; 32], 1, 1).unwrap())
    .unwrap();
laptop.tombstone("draft", 1, HlcWord::new(1_700_000_001_000, 0));
assert_eq!(laptop.cell("draft").unwrap().value(), None);
assert_eq!(
    laptop.verify_delete::<16>("draft", None),
    Some(DeleteVerdict::UnreceiptedDelete)
);

// A peer that still holds a newer live write cannot resurrect the cell.
let mut phone = MemoryStore::new("phone");
phone
    .write(
        "draft",
        HlcWord::new(1_700_000_009_000, 0),
        Edit::new(0, 16, [0x22; 32], 2, 1).unwrap(),
    )
    .unwrap();
phone.merge(&laptop);
assert_eq!(phone.cell("draft").unwrap().value(), None);
assert!(phone.cell("draft").unwrap().is_tombstoned());
```

A tombstone can bind a `forget-cert` erasure receipt. Binding stores the
canonical receipt bytes. Certified erasure is a separate verdict:
`verify_delete` asks `forget_cert::verify_erasure` against the forget-cert
store. A tombstone with no bound receipt verifies as `UnreceiptedDelete`,
never as certified erasure. A receipt presented against a live cell is
refused.

## Transport frame convention

Store bytes can be wrapped as `MLFRAM1`:

```text
"MLFRAM1" | payload_len u32 | canonical MLAT bytes | sha256(payload)[32]
```

That is a byte convention for one image. It is not a network stack.
`bare-lattice` is still not a dependency.

## What this does not do

- **A tombstone is not a disk wipe.** It hides the live value. Key shred,
  backups, and replica media stay with forget-cert and the operator.
- **No certified erasure from a bare tombstone.** Without a bound receipt
  that forget-cert verifies, the delete is unreceipted.
- **Opaque digests.** The lattice compares content digests for equality;
  it never hashes or interprets content. Binding compares the receipt's
  target digest to the digest recorded at tombstone time.
- **Clock packings differ.** `HlcWord` (weight-lattice) and `Hlc`
  (weight-journal) are not interchangeable raw words.

## Composition

Consumes published crates by version; composes their join/merge, never
duplicates it:

- `weight-lattice 0.1.1` — the join cells (Or-set, LWW register, HLC word).
- `tensor-region-merge 0.1.1` — deterministic conflict provenance.
- `receipt-ledger 0.1.0` — the receipt chain, tamper localization, replay.
- `forget-cert 0.2.0` — erasure receipts and `verify_erasure`.

`bare-lattice` is deliberately not a dependency: every published version
needs rustc 1.79 or newer, while this crate's MSRV is 1.70, so the join-cell
role is mapped onto `weight-lattice` (the same join-semilattice discipline)
without depending on it. The evidence is in `RESULTS.md`.

MSRV 1.70. `#![forbid(unsafe_code)]`. Zero third-party dependencies beyond
the four crates above. `publish = false` at the 0.2.0 session. Subsequently published on crates.io (max 0.2.0 at this prose correction).

## License

MIT OR Apache-2.0 — see [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
