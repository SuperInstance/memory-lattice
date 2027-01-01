//! Delete verification: tombstone, unreceipted delete, and certified erasure
//! stay distinct verdicts.
//!
//! A tombstone without a bound receipt is [`DeleteVerdict::UnreceiptedDelete`].
//! It is never certified erasure. Certified erasure requires a bound
//! `forget-cert` receipt whose `target_digest` matches the digest recorded
//! at tombstone time, plus `forget_cert::verify_erasure` against the
//! forget-cert store. A receipt presented against a live cell is refused.

use forget_cert::{verify_erasure, ErasureReceipt, ErasureStore, ErasureVerdict};

use crate::cell::MemoryCell;

/// Why a delete claim was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteRefuseReason {
    /// A receipt was presented against a cell that is not tombstoned.
    LiveCell,
    /// A bound receipt's target digest does not match the tombstone record.
    TargetMismatch,
    /// Bound receipt bytes failed `forget-cert` decode.
    ReceiptDecode,
    /// A receipt is bound, but no forget-cert store was supplied.
    StoreAbsent,
    /// The presented receipt is not the receipt bound on the tombstone.
    ReceiptNotBound,
    /// Bound receipts certified different erasure modes.
    ModeConflict,
    /// `forget-cert` returned `NotErased` or `Forged`.
    ForgetCert(ErasureVerdict),
}

/// The typed outcome of verifying a cell's delete state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteVerdict {
    /// The cell is not tombstoned.
    Live,
    /// Tombstoned, and no erasure receipt is bound. Not certified erasure.
    UnreceiptedDelete,
    /// Tombstoned, bound receipt verified `ErasedLogical`.
    CertifiedLogical,
    /// Tombstoned, bound receipt verified `ErasedCryptographic`.
    CertifiedCryptographic,
    /// The claim was refused. Never a certified erasure.
    Refused(DeleteRefuseReason),
}

impl DeleteVerdict {
    /// Whether the verdict is a certified erasure of either mode.
    pub const fn certified(self) -> bool {
        matches!(
            self,
            DeleteVerdict::CertifiedLogical | DeleteVerdict::CertifiedCryptographic
        )
    }

    /// Stable wire code.
    pub const fn code(self) -> &'static str {
        match self {
            DeleteVerdict::Live => "LIVE",
            DeleteVerdict::UnreceiptedDelete => "UNRECEIPTED-DELETE",
            DeleteVerdict::CertifiedLogical => "CERTIFIED-LOGICAL",
            DeleteVerdict::CertifiedCryptographic => "CERTIFIED-CRYPTOGRAPHIC",
            DeleteVerdict::Refused(_) => "REFUSED",
        }
    }
}

/// Verify a cell's own tombstone and any bound receipts.
///
/// `store` is the forget-cert store the receipt was issued on. A bound
/// receipt with `store == None` is [`DeleteVerdict::Refused`] with
/// [`DeleteRefuseReason::StoreAbsent`], never certified.
pub fn verify_cell_delete<const N: usize>(
    cell: &MemoryCell,
    store: Option<&ErasureStore<N>>,
) -> DeleteVerdict {
    if !cell.is_tombstoned() {
        return DeleteVerdict::Live;
    }
    let bound: Vec<&[u8]> = cell
        .tombstones()
        .iter()
        .filter_map(|record| record.receipt_bytes())
        .collect();
    if bound.is_empty() {
        return DeleteVerdict::UnreceiptedDelete;
    }
    let store = match store {
        Some(store) => store,
        None => return DeleteVerdict::Refused(DeleteRefuseReason::StoreAbsent),
    };

    let mut saw_logical = false;
    let mut saw_crypto = false;
    for record in cell.tombstones() {
        let bytes = match record.receipt_bytes() {
            Some(bytes) => bytes,
            None => continue,
        };
        let receipt = match ErasureReceipt::from_bytes(bytes) {
            Ok(receipt) => receipt,
            Err(_) => return DeleteVerdict::Refused(DeleteRefuseReason::ReceiptDecode),
        };
        if receipt.target_digest != record.target_digest() {
            return DeleteVerdict::Refused(DeleteRefuseReason::TargetMismatch);
        }
        match verify_erasure(&receipt, store) {
            ErasureVerdict::ErasedLogical => saw_logical = true,
            ErasureVerdict::ErasedCryptographic => saw_crypto = true,
            other => return DeleteVerdict::Refused(DeleteRefuseReason::ForgetCert(other)),
        }
    }
    match (saw_logical, saw_crypto) {
        (true, false) => DeleteVerdict::CertifiedLogical,
        (false, true) => DeleteVerdict::CertifiedCryptographic,
        (true, true) => DeleteVerdict::Refused(DeleteRefuseReason::ModeConflict),
        (false, false) => DeleteVerdict::UnreceiptedDelete,
    }
}

/// Verify a receipt presented against a cell.
///
/// A live cell is always [`DeleteVerdict::Refused`] with
/// [`DeleteRefuseReason::LiveCell`], even if the caller also asks
/// forget-cert. An unreceipted tombstone stays
/// [`DeleteVerdict::UnreceiptedDelete`]: an unbound receipt does not
/// upgrade the delete to certified erasure. A presented receipt that is
/// not the bound receipt is refused.
pub fn verify_presented_receipt<const N: usize>(
    cell: &MemoryCell,
    receipt: &ErasureReceipt,
    store: &ErasureStore<N>,
) -> DeleteVerdict {
    // forget-cert's own check still runs; its verdict cannot certify a live
    // cell or an unbound tombstone.
    let _forget = verify_erasure(receipt, store);
    if !cell.is_tombstoned() {
        return DeleteVerdict::Refused(DeleteRefuseReason::LiveCell);
    }
    let presented = receipt.to_bytes();
    let bound_match = cell.tombstones().iter().any(|record| {
        record
            .receipt_bytes()
            .map(|bytes| bytes == presented.as_slice())
            .unwrap_or(false)
    });
    if !bound_match {
        let any_bound = cell
            .tombstones()
            .iter()
            .any(|record| record.receipt_bytes().is_some());
        if !any_bound {
            return DeleteVerdict::UnreceiptedDelete;
        }
        return DeleteVerdict::Refused(DeleteRefuseReason::ReceiptNotBound);
    }
    verify_cell_delete(cell, Some(store))
}
