//! # memory-lattice
//!
//! Offline-first CRDT agent memory: named memory cells that auto-resolve
//! conflicts across devices with receipted merges. No cloud account.
//!
//! An agent's memory lives on the devices it runs on — a laptop, a phone,
//! a home server — and each device edits its copy independently, offline.
//! [`MemoryStore`] joins those copies cell-by-cell through published CRDT
//! join cells, so the merged state does not depend on merge order, and every
//! merge emits a hash-chained [`receipt_ledger::Receipt`] recording the
//! pre/post store digests and which cells changed.
//!
//! ## Composition (not duplication)
//!
//! - `weight-lattice 0.1.1` (by version): the join-semilattice cells —
//!   [`weight_lattice::ActorCounts`] (the per-actor Or-set of observations),
//!   [`weight_lattice::LwwCell`] (the last-writer-wins content register),
//!   [`weight_lattice::HlcWord`] (the logical clock). The lattice code is
//!   theirs; this crate composes it.
//! - `tensor-region-merge 0.1.1` (by version): [`tensor_region_merge::Lane`]
//!   and [`tensor_region_merge::merge`] for deterministic, provenance-carrying
//!   conflict reports over concurrent region edits.
//! - `receipt-ledger 0.1.0` (by version): every merge is receipted —
//!   [`receipt_ledger::Ledger`], [`receipt_ledger::Receipt`],
//!   [`receipt_ledger::payload_sha256`], with tamper localization and replay.
//! - `bare-lattice`: NOT a dependency — every published version requires
//!   rustc >= 1.79 while this crate's MSRV is 1.70; the join-cell role is
//!   mapped onto weight-lattice (see `Cargo.toml` and RESULTS.md).
//!
//! ## The laws
//!
//! Cell joins are idempotent, commutative and associative (they inherit that
//! discipline from the composed crates), so
//!
//! ```text
//! merge(a, b)  == merge(b, a)          (commutativity)
//! merge(merge(a, b), c) == merge(a, merge(b, c))   (associativity)
//! merge(a, a)  == a                    (idempotence)
//! ```
//!
//! hold on the merged store's canonical bytes, whatever the merge order. The
//! test suite pins this over fixed-seed random edits, pins a golden merged
//! digest, receipts every merge, and carries a negative control: a
//! deliberately non-convergent "merge" is caught by the same law harness.
//!
//! ## What this does not do
//!
//! - No delete: a memory cell, once written, cannot be removed by a join
//!   (tombstones are a stage-2 concern, cf. the forget-cert lane).
//! - No transport: this crate defines the merge algebra and the receipts,
//!   not how stores travel between devices.
//! - Digests are opaque: the lattice compares them, it never hashes or
//!   interprets content.
//!
//! ```
//! use memory_lattice::{Edit, HlcWord, MemoryStore};
//!
//! // Two devices, edited independently and offline.
//! let mut laptop = MemoryStore::new("laptop");
//! let mut phone = MemoryStore::new("phone");
//!
//! let ts0 = HlcWord::new(1_700_000_000_000, 0);
//! let ts1 = HlcWord::new(1_700_000_001_000, 0);
//!
//! let laptop_write = Edit::new(0, 64, [0xAA; 32], 1, 1).unwrap();
//! laptop.write("user-prefers-dark-mode", ts0, laptop_write).unwrap();
//!
//! let phone_write = Edit::new(0, 64, [0xBB; 32], 2, 1).unwrap();
//! phone.write("user-prefers-dark-mode", ts1, phone_write).unwrap();
//!
//! // Offline reconcile: merge in either order -> the same state.
//! let mut a = laptop.clone();
//! let mut b = phone.clone();
//! let ab = a.merge(&b);
//! let ba = b.merge(&a);
//! assert_eq!(ab.post_digest, ba.post_digest);
//!
//! // The fresher write wins deterministically; the merge is receipted.
//! assert_eq!(
//!     a.cell("user-prefers-dark-mode").unwrap().value(),
//!     Some([0xBB; 32])
//! );
//! assert_eq!(a.ledger().len(), 1);
//! assert!(a.merge_events()[0].payload_digest == ab.payload_digest);
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod cell;
pub mod encoding;
pub mod receipt;
pub mod store;

pub use cell::MemoryCell;
pub use encoding::{DecodeError, OrderKind, MAGIC, VERSION};
pub use receipt::{CellConflict, MergeOutcome, ACTION_CLEAN, ACTION_CONFLICTED};
pub use store::MemoryStore;

// Composition re-exports: callers of this crate get the composed types
// without adding the dependencies themselves.
pub use receipt_ledger::{digest_hex, Digest, Ledger, Receipt, Verdict, VerifyFault};
pub use tensor_region_merge::{ConflictReport, Edit, Lane, MergeResult, Region};
pub use weight_lattice::{ActorCounts, HlcWord, LwwCell};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
