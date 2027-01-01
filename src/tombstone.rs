//! Tombstone records: the grow-only delete mark on a memory cell.
//!
//! A tombstone is a set of [`TombstoneRecord`]s. Join is set union, so the
//! mark is idempotent, commutative and associative. Once the set is
//! non-empty the cell stays tombstoned: a later live write on another
//! replica cannot resurrect it through merge.
//!
//! A record may carry canonical `forget-cert` receipt bytes. Union keeps
//! every distinct receipt. A disagreeing receipt is not dropped in order to
//! certify the survivor.

use weight_lattice::HlcWord;

/// One tombstone observation.
///
/// `target_digest` is the content digest recorded at tombstone time, or
/// `[0; 32]` when the cell had no live value. The digest is opaque: this
/// crate compares it, it does not re-hash content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TombstoneRecord {
    ts: HlcWord,
    actor: u64,
    target_digest: [u8; 32],
    receipt: Option<Vec<u8>>,
}

impl TombstoneRecord {
    /// Build a record. `receipt` is canonical `forget-cert` receipt bytes
    /// when the delete is bound, otherwise `None`.
    pub fn new(ts: HlcWord, actor: u64, target_digest: [u8; 32], receipt: Option<Vec<u8>>) -> Self {
        Self {
            ts,
            actor,
            target_digest,
            receipt,
        }
    }

    /// Logical time of this tombstone observation.
    pub fn ts(&self) -> HlcWord {
        self.ts
    }

    /// Actor that recorded the tombstone.
    pub fn actor(&self) -> u64 {
        self.actor
    }

    /// Content digest recorded at tombstone time.
    pub fn target_digest(&self) -> [u8; 32] {
        self.target_digest
    }

    /// Canonical bound receipt bytes, if any.
    pub fn receipt_bytes(&self) -> Option<&[u8]> {
        self.receipt.as_deref()
    }

    /// Canonical sort key: time, actor, digest, then receipt bytes.
    /// `None` sorts before any receipt.
    pub(crate) fn cmp_key(&self, other: &Self) -> core::cmp::Ordering {
        self.ts
            .raw()
            .cmp(&other.ts.raw())
            .then(self.actor.cmp(&other.actor))
            .then(self.target_digest.cmp(&other.target_digest))
            .then(match (&self.receipt, &other.receipt) {
                (None, None) => core::cmp::Ordering::Equal,
                (None, Some(_)) => core::cmp::Ordering::Less,
                (Some(_), None) => core::cmp::Ordering::Greater,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

/// Insert `record` into a canonical tombstone set. Returns whether the set
/// grew. Identical records collapse.
pub(crate) fn insert_record(set: &mut Vec<TombstoneRecord>, record: TombstoneRecord) -> bool {
    match set.binary_search_by(|existing| existing.cmp_key(&record)) {
        Ok(_) => false,
        Err(i) => {
            set.insert(i, record);
            true
        }
    }
}

/// Set-union `other` into `set`. Returns whether `set` grew.
pub(crate) fn union_records(set: &mut Vec<TombstoneRecord>, other: &[TombstoneRecord]) -> bool {
    let mut grew = false;
    for record in other {
        if insert_record(set, record.clone()) {
            grew = true;
        }
    }
    grew
}

/// True when the slice is strictly ascending and duplicate-free.
pub(crate) fn records_are_canonical(records: &[TombstoneRecord]) -> bool {
    records
        .windows(2)
        .all(|pair| pair[0].cmp_key(&pair[1]) == core::cmp::Ordering::Less)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ts: u64, actor: u64, digest: u8, receipt: Option<Vec<u8>>) -> TombstoneRecord {
        TombstoneRecord::new(HlcWord::from_raw(ts), actor, [digest; 32], receipt)
    }

    #[test]
    fn union_is_commutative_and_idempotent() {
        let a = rec(1, 1, 0xAA, None);
        let b = rec(2, 2, 0xBB, Some(vec![1, 2, 3]));
        let mut ab = Vec::new();
        insert_record(&mut ab, a.clone());
        union_records(&mut ab, std::slice::from_ref(&b));
        let mut ba = Vec::new();
        insert_record(&mut ba, b);
        union_records(&mut ba, std::slice::from_ref(&a));
        assert_eq!(ab, ba);
        let before = ab.clone();
        assert!(!union_records(&mut ab, &before));
        assert_eq!(ab, before);
        assert!(records_are_canonical(&ab));
    }
}
