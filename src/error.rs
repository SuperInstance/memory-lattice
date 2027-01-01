//! Typed refusals for writes and receipt binding.

use tensor_region_merge::EditError;

/// Why a cell write was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellError {
    /// The region edit was refused by `tensor-region-merge`.
    Edit(EditError),
    /// The cell is tombstoned. The write was not applied.
    Tombstoned,
}

/// Why a store write or receipt bind was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The region edit was refused by `tensor-region-merge`.
    Edit(EditError),
    /// The named cell is tombstoned. The write was not applied.
    Tombstoned,
    /// No cell of that name exists.
    MissingCell,
    /// The cell is not tombstoned, so a receipt cannot be bound.
    NotTombstoned,
    /// The receipt's target digest does not match the digest recorded at
    /// tombstone time.
    TargetMismatch,
    /// The receipt bytes are not a canonical `forget-cert` receipt.
    ReceiptDecode,
}

impl From<EditError> for CellError {
    fn from(e: EditError) -> Self {
        CellError::Edit(e)
    }
}

impl From<EditError> for StoreError {
    fn from(e: EditError) -> Self {
        StoreError::Edit(e)
    }
}

impl core::fmt::Display for CellError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CellError::Edit(e) => write!(f, "edit refused: {e:?}"),
            CellError::Tombstoned => f.write_str("cell is tombstoned"),
        }
    }
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StoreError::Edit(e) => write!(f, "edit refused: {e:?}"),
            StoreError::Tombstoned => f.write_str("cell is tombstoned"),
            StoreError::MissingCell => f.write_str("cell is missing"),
            StoreError::NotTombstoned => f.write_str("cell is not tombstoned"),
            StoreError::TargetMismatch => f.write_str("receipt target digest mismatch"),
            StoreError::ReceiptDecode => f.write_str("receipt decode failed"),
        }
    }
}

impl std::error::Error for CellError {}
impl std::error::Error for StoreError {}
