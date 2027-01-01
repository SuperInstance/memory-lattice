//! The memory store: a collection of named cells, joined cell-by-cell,
//! receipted on every merge.
//!
//! A [`MemoryStore`] is what one device holds. Two stores edited
//! independently and offline are merged with [`MemoryStore::merge`], which
//! joins the underlying CRDT cells so the merged state is the same whatever
//! order the stores are merged in — the join-semilattice law the composed
//! crates guarantee — and pushes one `receipt-ledger` receipt recording the
//! pre/post digests, the changed cells, and any conflict provenance.

use std::collections::BTreeMap;
use std::string::String;

use forget_cert::ErasureReceipt;
use receipt_ledger::{payload_sha256, Digest, Ledger, Receipt, Verdict};
use tensor_region_merge::Edit;
use weight_lattice::{HlcWord, JoinSemilattice};

use crate::cell::MemoryCell;
use crate::delete::{verify_cell_delete, verify_presented_receipt, DeleteVerdict};
use crate::error::StoreError;
use crate::receipt::{
    merge_record_bytes, CellConflict, MergeOutcome, ACTION_CLEAN, ACTION_CONFLICTED,
};

/// Actor label used when a store is built with an empty device label (the
/// ledger refuses empty actor labels; this keeps the store total).
const FALLBACK_DEVICE: &str = "memory-lattice/unlabeled";

/// Canonical receipt bytes, refused unless decode and re-encode agree.
fn canonical_receipt_bytes(receipt: &ErasureReceipt) -> Result<Vec<u8>, StoreError> {
    let bytes = receipt.to_bytes();
    match ErasureReceipt::from_bytes(&bytes) {
        Ok(decoded) if decoded.to_bytes() == bytes => Ok(bytes),
        _ => Err(StoreError::ReceiptDecode),
    }
}

/// One device's copy of the agent memory.
///
/// The device label is a receipt-side identity, not state: it is not part of
/// the canonical encoding, so two stores with the same cells and clock have
/// the same digest regardless of their labels.
#[derive(Clone, Debug)]
pub struct MemoryStore {
    device: &'static str,
    pub(crate) clock: HlcWord,
    pub(crate) cells: BTreeMap<String, MemoryCell>,
    ledger: Ledger,
}

impl MemoryStore {
    /// A new empty store for `device`. An empty label falls back to
    /// [`FALLBACK_DEVICE`] so the receipt ledger can never refuse a push.
    pub fn new(device: &'static str) -> Self {
        let device = if device.is_empty() {
            FALLBACK_DEVICE
        } else {
            device
        };
        Self {
            device,
            clock: HlcWord::default(),
            cells: BTreeMap::new(),
            ledger: Ledger::new(),
        }
    }

    /// The device label this store receipts merges under.
    pub fn device(&self) -> &str {
        self.device
    }

    /// The store's logical clock: the maximum timestamp ever recorded on
    /// this device or merged in. Join semantics is `max`.
    pub fn clock(&self) -> HlcWord {
        self.clock
    }

    /// How many cells the store holds.
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// The canonical cell names, ascending.
    pub fn cell_names(&self) -> impl Iterator<Item = &str> {
        self.cells.keys().map(|name| name.as_str())
    }

    /// Replace a whole cell (returns the previous one, if any).
    ///
    /// This is a LOCAL state operation — initialise or transplant, the
    /// bare-lattice `set` discipline. It breaks monotonicity if applied to
    /// merged state; the receipted merge path never uses it.
    pub fn replace_cell(&mut self, name: &str, cell: MemoryCell) -> Option<MemoryCell> {
        self.cells.insert(name.to_string(), cell)
    }

    /// The cell named `name`, if present.
    pub fn cell(&self, name: &str) -> Option<&MemoryCell> {
        self.cells.get(name)
    }

    /// The mutable cell named `name`, if present and not tombstoned.
    ///
    /// A tombstoned cell returns `None` so a casual mutation cannot restore
    /// a live value. [`replace_cell`](Self::replace_cell) remains the
    /// disclosed local transplant.
    pub fn cell_mut(&mut self, name: &str) -> Option<&mut MemoryCell> {
        match self.cells.get(name) {
            Some(cell) if cell.is_tombstoned() => None,
            Some(_) => self.cells.get_mut(name),
            None => None,
        }
    }

    /// Record a region write to `name`: the edit joins the cell's lane, the
    /// content digest joins the LWW register, and `edit.actor` becomes an
    /// observer.
    ///
    /// A tombstoned cell is refused with [`StoreError::Tombstoned`] and is
    /// not mutated. 0.1.0 returned `Result<(), EditError>`; the move to
    /// [`StoreError`] is disclosed in RESULTS.md.
    pub fn write(&mut self, name: &str, ts: HlcWord, edit: Edit) -> Result<(), StoreError> {
        if self
            .cells
            .get(name)
            .map(|cell| cell.is_tombstoned())
            .unwrap_or(false)
        {
            return Err(StoreError::Tombstoned);
        }
        let cell = self
            .cells
            .entry(name.to_string())
            .or_insert_with(|| MemoryCell::new(name));
        cell.write(ts, edit).map_err(|e| match e {
            crate::error::CellError::Edit(edit) => StoreError::Edit(edit),
            crate::error::CellError::Tombstoned => StoreError::Tombstoned,
        })?;
        self.clock.join(&ts);
        Ok(())
    }

    /// Record that `actor` observed `name` at `ts` (no content change).
    ///
    /// A tombstoned cell ignores the observation. Use
    /// [`try_observe`](Self::try_observe) to see the refusal.
    pub fn observe(&mut self, name: &str, actor: u32, ts: HlcWord) {
        let _ = self.try_observe(name, actor, ts);
    }

    /// Record an observation, refusing a tombstoned cell.
    pub fn try_observe(&mut self, name: &str, actor: u32, ts: HlcWord) -> Result<(), StoreError> {
        if self
            .cells
            .get(name)
            .map(|cell| cell.is_tombstoned())
            .unwrap_or(false)
        {
            return Err(StoreError::Tombstoned);
        }
        let cell = self
            .cells
            .entry(name.to_string())
            .or_insert_with(|| MemoryCell::new(name));
        cell.try_record_observation(actor, ts)
            .map_err(|_| StoreError::Tombstoned)?;
        self.clock.join(&ts);
        Ok(())
    }

    /// Record a content write to `name` without a region edit.
    ///
    /// A tombstoned cell ignores the write. Use
    /// [`try_set_value`](Self::try_set_value) to see the refusal.
    pub fn set_value(&mut self, name: &str, actor: u32, ts: HlcWord, digest: [u8; 32]) {
        let _ = self.try_set_value(name, actor, ts, digest);
    }

    /// Record a content write, refusing a tombstoned cell.
    pub fn try_set_value(
        &mut self,
        name: &str,
        actor: u32,
        ts: HlcWord,
        digest: [u8; 32],
    ) -> Result<(), StoreError> {
        if self
            .cells
            .get(name)
            .map(|cell| cell.is_tombstoned())
            .unwrap_or(false)
        {
            return Err(StoreError::Tombstoned);
        }
        let cell = self
            .cells
            .entry(name.to_string())
            .or_insert_with(|| MemoryCell::new(name));
        cell.try_set_value(actor, ts, digest)
            .map_err(|_| StoreError::Tombstoned)?;
        self.clock.join(&ts);
        Ok(())
    }

    /// Tombstone `name` without a receipt. Creates the cell if it is
    /// missing, so the delete propagates on merge. The verdict of this
    /// delete is unreceipted, never certified erasure.
    pub fn tombstone(&mut self, name: &str, actor: u32, ts: HlcWord) {
        let cell = self
            .cells
            .entry(name.to_string())
            .or_insert_with(|| MemoryCell::new(name));
        cell.apply_tombstone(actor, ts, None);
        self.clock.join(&ts);
    }

    /// Tombstone `name` and bind a forget-cert receipt.
    ///
    /// The receipt's `target_digest` must equal the content digest recorded
    /// at tombstone time (`[0; 32]` when the cell had no live value). The
    /// receipt is stored as canonical bytes. Binding does not by itself
    /// certify erasure: [`verify_delete`](Self::verify_delete) still asks
    /// forget-cert.
    pub fn tombstone_receipted(
        &mut self,
        name: &str,
        actor: u32,
        ts: HlcWord,
        receipt: &ErasureReceipt,
    ) -> Result<(), StoreError> {
        let bytes = canonical_receipt_bytes(receipt)?;
        let cell = self
            .cells
            .entry(name.to_string())
            .or_insert_with(|| MemoryCell::new(name));
        let target = if cell.is_tombstoned() {
            let matched = cell
                .tombstones()
                .iter()
                .any(|record| record.target_digest() == receipt.target_digest);
            if !matched {
                return Err(StoreError::TargetMismatch);
            }
            receipt.target_digest
        } else {
            cell.register_digest().unwrap_or([0u8; 32])
        };
        if receipt.target_digest != target {
            // Do not leave a newly created empty cell behind if the name
            // was missing and the bind failed before any tombstone.
            let drop_empty = !cell.is_tombstoned() && cell.is_bottom();
            if drop_empty {
                self.cells.remove(name);
            }
            return Err(StoreError::TargetMismatch);
        }
        cell.apply_tombstone_for_target(actor, ts, target, Some(bytes));
        self.clock.join(&ts);
        Ok(())
    }

    /// Bind a forget-cert receipt onto an existing tombstone.
    pub fn bind_erasure_receipt(
        &mut self,
        name: &str,
        actor: u32,
        ts: HlcWord,
        receipt: &ErasureReceipt,
    ) -> Result<(), StoreError> {
        let bytes = canonical_receipt_bytes(receipt)?;
        let cell = self.cells.get_mut(name).ok_or(StoreError::MissingCell)?;
        if !cell.is_tombstoned() {
            return Err(StoreError::NotTombstoned);
        }
        let matches = cell
            .tombstones()
            .iter()
            .any(|record| record.target_digest() == receipt.target_digest);
        if !matches {
            return Err(StoreError::TargetMismatch);
        }
        cell.apply_tombstone_for_target(actor, ts, receipt.target_digest, Some(bytes));
        self.clock.join(&ts);
        Ok(())
    }

    /// Verify the delete state of `name` against an optional forget-cert
    /// store. A missing cell is [`DeleteVerdict::Live`] only when absent
    /// and never written; a missing name returns `None`.
    pub fn verify_delete<const N: usize>(
        &self,
        name: &str,
        store: Option<&forget_cert::ErasureStore<N>>,
    ) -> Option<DeleteVerdict> {
        self.cells
            .get(name)
            .map(|cell| verify_cell_delete(cell, store))
    }

    /// Verify a receipt presented against `name`.
    pub fn verify_presented<const N: usize>(
        &self,
        name: &str,
        receipt: &ErasureReceipt,
        store: &forget_cert::ErasureStore<N>,
    ) -> Option<DeleteVerdict> {
        self.cells
            .get(name)
            .map(|cell| verify_presented_receipt(cell, receipt, store))
    }

    /// The canonical store digest: SHA-256 over the canonical encoding.
    ///
    /// Two stores have the same digest exactly when they hold the same
    /// state — the byte-exact identity the convergence laws are stated over.
    pub fn digest(&self) -> Digest {
        payload_sha256(&self.to_bytes())
    }

    /// The receipt ledger: one hash-chained receipt per merge.
    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// Mutable access to the receipt ledger (tamper-evidence tests and
    /// advanced audit paths; mutating a stored receipt breaks the chain by
    /// design, and [`Ledger::verify`] then fails at that exact record).
    pub fn ledger_mut(&mut self) -> &mut Ledger {
        &mut self.ledger
    }

    /// The merge receipts in append order — the events a replay re-derives
    /// the chain from.
    pub fn merge_events(&self) -> Vec<Receipt> {
        self.ledger.iter().map(|entry| entry.receipt).collect()
    }

    /// Join `other` into this store, cell by cell, and receipt the merge.
    ///
    /// The join is the field-wise join of the composed CRDT cells
    /// (idempotent, commutative, associative), so the post-merge state is
    /// the same whatever order stores are merged in. Cells present on only
    /// one side are carried over whole; for cells present on both sides with
    /// non-empty edit lanes, [`tensor_region_merge::merge`] runs over the
    /// union of the lanes and any conflict is reported with full provenance
    /// into the outcome and the receipt.
    ///
    /// The merge pushes exactly one receipt onto [`ledger`](Self::ledger):
    /// actor = the device label, action kind
    /// [`ACTION_CLEAN`](crate::ACTION_CLEAN) or
    /// [`ACTION_CONFLICTED`](crate::ACTION_CONFLICTED), verdict `Accept` (the
    /// merge converged; conflicts are provenance, not failure), payload = the
    /// canonical merge record.
    pub fn merge(&mut self, other: &MemoryStore) -> MergeOutcome {
        let pre_digest = self.digest();

        // Canonical name union (owned strings: the join mutates self.cells).
        let mut names: Vec<String> = self
            .cells
            .keys()
            .chain(other.cells.keys())
            .cloned()
            .collect();
        names.sort_unstable();
        names.dedup();

        let mut changed: Vec<String> = Vec::new();
        let mut conflicts: Vec<CellConflict> = Vec::new();
        for name in &names {
            match (self.cells.get_mut(name), other.cells.get(name)) {
                (Some(mine), Some(theirs)) => {
                    // Conflict provenance first: merge is a pure function of
                    // the union of the lanes, so both sides report the same
                    // conflicts whichever order they ask in.
                    if let Some(result) = mine.merge_result_with(theirs) {
                        if result.is_conflicted() {
                            conflicts.push(CellConflict {
                                cell: name.clone(),
                                result,
                            });
                        }
                    }
                    if mine.changed_by(theirs) {
                        changed.push(name.clone());
                    }
                }
                (Some(_), None) => {}
                (None, Some(theirs)) => {
                    self.cells.insert(name.clone(), theirs.clone());
                    changed.push(name.clone());
                }
                (None, None) => {
                    unreachable!("names come from the union of the two key sets")
                }
            }
        }
        self.clock.join(&other.clock);

        let post_digest = self.digest();
        let record = merge_record_bytes(
            pre_digest,
            post_digest,
            self.clock.raw(),
            &changed,
            &conflicts,
        );
        let payload_digest = payload_sha256(&record);
        let action_kind = if conflicts.is_empty() {
            ACTION_CLEAN
        } else {
            ACTION_CONFLICTED
        };
        let receipt = Receipt::new(
            self.device,
            action_kind,
            payload_digest,
            Verdict::Accept,
            self.clock.raw(),
            None,
        );
        let head = self
            .ledger
            .push(receipt)
            .expect("device label is non-empty by construction");

        MergeOutcome {
            changed,
            conflicts,
            pre_digest,
            post_digest,
            head,
            record,
            payload_digest,
        }
    }

    /// Rebuild a store from decoded parts (canonical encoding only).
    pub(crate) fn from_restored(cells: BTreeMap<String, MemoryCell>, clock: HlcWord) -> Self {
        Self {
            device: crate::encoding::RESTORED_DEVICE,
            clock,
            cells,
            ledger: Ledger::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use receipt_ledger::Outcome;

    fn ts(millis: u64) -> HlcWord {
        HlcWord::new(millis, 0)
    }

    #[test]
    fn empty_device_label_falls_back() {
        let s = MemoryStore::new("");
        assert_eq!(s.device(), FALLBACK_DEVICE);
    }

    #[test]
    fn write_observes_and_ticks_the_clock() {
        let mut s = MemoryStore::new("unit");
        let edit = Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap();
        s.write("fact", ts(5_000), edit).unwrap();
        assert_eq!(s.clock(), ts(5_000));
        assert_eq!(s.cell("fact").unwrap().observations().count(1), 1);
    }

    #[test]
    fn merge_receipts_exactly_once() {
        let mut a = MemoryStore::new("a");
        let b = MemoryStore::new("b");
        let edit = Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap();
        a.write("fact", ts(1_000), edit).unwrap();
        assert_eq!(a.ledger().len(), 0);
        let outcome = a.merge(&b);
        assert_eq!(a.ledger().len(), 1);
        assert_eq!(a.ledger().root(), outcome.head);
        assert!(matches!(
            a.ledger().verify(None),
            Ok(Outcome::Unanchored { .. })
        ));
    }

    #[test]
    fn digest_is_the_sha256_of_the_encoding() {
        let s = MemoryStore::new("unit");
        let bytes = s.to_bytes();
        assert_eq!(s.digest(), payload_sha256(&bytes));
    }
}
