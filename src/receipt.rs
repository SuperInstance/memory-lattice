//! Merge outcomes and the merge-receipt payload.
//!
//! Every [`MemoryStore::merge`](crate::MemoryStore::merge) emits exactly one
//! `receipt-ledger` receipt. The receipt's payload is the canonical bytes of
//! a merge record (`MLMRGE1`), digested with
//! [`receipt_ledger::payload_sha256`]:
//!
//! ```text
//! "MLMRGE1" | pre_digest[32] | post_digest[32] | clock u64
//!           | changed_count u32 | per changed cell: name_len u32 | name
//!           | conflict_count u32
//!             | per conflicted cell: name_len u32 | name
//!               | summary_len u32 | tensor-region-merge Summary bytes
//! ```
//!
//! So the receipt proves, in one hash: the store state before and after the
//! merge, the merged clock, exactly which cells changed, and — for every
//! cell whose concurrent region edits conflicted — the full
//! tensor-region-merge conflict summary with provenance.

use std::string::String;

use receipt_ledger::Digest;
use tensor_region_merge::MergeResult;

/// Receipt action kind for a merge with no reported region conflicts.
pub const ACTION_CLEAN: &str = "memory-merge";

/// Receipt action kind for a merge that reported at least one region
/// conflict. The verdict stays [`receipt_ledger::Verdict::Accept`]: the merge
/// converged — the conflicts are provenance, not failure.
pub const ACTION_CONFLICTED: &str = "memory-merge-conflicted";

/// One conflicted cell of a merge: the cell name plus the deterministic
/// [`tensor_region_merge`] outcome over the union of the two sides' edit
/// lanes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellConflict {
    /// The canonical name of the conflicted cell.
    pub cell: String,
    /// The merge outcome: applied regions, reported conflicts, stats.
    pub result: MergeResult,
}

/// What one [`MemoryStore::merge`](crate::MemoryStore::merge) did.
#[derive(Clone, Debug)]
pub struct MergeOutcome {
    /// Canonical names of the cells that changed, ascending.
    pub changed: Vec<String>,
    /// The cells whose concurrent edits conflicted, with provenance.
    pub conflicts: Vec<CellConflict>,
    /// The canonical store digest before the merge.
    pub pre_digest: Digest,
    /// The canonical store digest after the merge.
    pub post_digest: Digest,
    /// The ledger chain head after the merge receipt was pushed.
    pub head: Digest,
    /// The canonical merge-record bytes (the receipt's payload).
    pub record: Vec<u8>,
    /// SHA-256 of [`record`](Self::record); equals the receipt's
    /// `payload_digest`.
    pub payload_digest: Digest,
}

/// The canonical bytes of one merge record: the receipt's payload.
pub fn merge_record_bytes(
    pre_digest: Digest,
    post_digest: Digest,
    clock: u64,
    changed: &[String],
    conflicts: &[CellConflict],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"MLMRGE1");
    out.extend_from_slice(&pre_digest);
    out.extend_from_slice(&post_digest);
    out.extend_from_slice(&clock.to_be_bytes());
    out.extend_from_slice(&(changed.len() as u32).to_be_bytes());
    for name in changed {
        out.extend_from_slice(&(name.len() as u32).to_be_bytes());
        out.extend_from_slice(name.as_bytes());
    }
    out.extend_from_slice(&(conflicts.len() as u32).to_be_bytes());
    for conflict in conflicts {
        out.extend_from_slice(&(conflict.cell.len() as u32).to_be_bytes());
        out.extend_from_slice(conflict.cell.as_bytes());
        let summary = conflict.result.summary().to_bytes();
        out.extend_from_slice(&(summary.len() as u32).to_be_bytes());
        out.extend_from_slice(&summary);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_starts_with_its_tag_and_is_deterministic() {
        let a = merge_record_bytes([1u8; 32], [2u8; 32], 7, &[], &[]);
        let b = merge_record_bytes([1u8; 32], [2u8; 32], 7, &[], &[]);
        assert_eq!(a, b);
        assert_eq!(&a[..7], b"MLMRGE1");
    }

    #[test]
    fn changed_and_conflict_lists_change_the_record() {
        let base = merge_record_bytes([1u8; 32], [2u8; 32], 7, &[], &[]);
        let with_change = merge_record_bytes([1u8; 32], [2u8; 32], 7, &["fact".to_string()], &[]);
        assert_ne!(base, with_change);
    }
}
