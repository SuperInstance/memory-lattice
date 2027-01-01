//! Canonical byte encoding: `MLAT` version 1.
//!
//! Layout (every integer big-endian, the weight-lattice convention):
//!
//! ```text
//! header:  magic[4] = b"MLAT" | version u8 = 1 | cell_count u64 | clock u64
//! cell:    name_len u32 | name UTF-8 bytes
//!          obs_count u64 | per lane: actor u64 | count u64 | last_seen u64
//!          value: ts u64 | actor u64 | digest[32]   (bottom = all zeros)
//!          lane_count u64 | per edit: offset u64 | len u64 | digest[32]
//!                           | actor u32 | seq u64
//! ```
//!
//! Cells are written in ascending name order, observation lanes in ascending
//! actor order, and lane edits in [`tensor_region_merge::Edit::cmp_key`]
//! order. The encoding is canonical: one store state has exactly one byte
//! string, and `from_bytes(to_bytes(store)) == store`.
//!
//! A store with no tombstoned cell ends after the last cell, byte-identical
//! to 0.1.0. When at least one cell is tombstoned, a trailer follows:
//!
//! ```text
//! "MLTOMB1" | tomb_count u32
//!   per tombstoned cell, ascending name:
//!     name_len u32 | name
//!     record_count u32
//!     per record, canonical order:
//!       ts u64 | actor u64 | target_digest[32]
//!       receipt_len u32 | receipt bytes
//! ```
//!
//! `receipt_len = 0` means the record is an unreceipted delete. A non-zero
//! receipt must be canonical `forget-cert` bytes whose `target_digest`
//! matches the record.

use std::collections::BTreeMap;
use std::string::String;

use forget_cert::ErasureReceipt;
use tensor_region_merge::{Edit, Region};
use weight_lattice::{ActorCounts, ActorLane, HlcWord, LwwCell};

use crate::cell::MemoryCell;
use crate::store::MemoryStore;
use crate::tombstone::{records_are_canonical, TombstoneRecord};

/// Magic bytes at the start of every encoded store.
pub const MAGIC: [u8; 4] = *b"MLAT";

/// Encoding version this crate writes and reads.
pub const VERSION: u8 = 1;

/// Trailer magic written only when at least one cell is tombstoned.
pub const TOMBSTONE_MAGIC: &[u8; 7] = b"MLTOMB1";

/// Device label given to a store rebuilt from bytes (the encoding does not
/// carry the label; it is a receipt-side identity, not state).
pub const RESTORED_DEVICE: &str = "memory-lattice/restored";

/// Which id sequence broke the canonical ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderKind {
    /// Cell names were not strictly ascending.
    CellName,
    /// Observation lanes were not strictly ascending by actor.
    ObservationActor,
    /// Lane edits were not in canonical [`Edit::cmp_key`] order.
    LaneEdit,
    /// Tombstone trailer names were not strictly ascending.
    TombstoneName,
    /// Tombstone records were not in canonical order.
    TombstoneRecord,
}

/// Errors from [`MemoryStore::from_bytes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The magic bytes did not match.
    BadMagic,
    /// The version byte is not one this crate reads.
    BadVersion,
    /// The input ended before the structure it declares.
    ShortInput {
        /// Bytes the structure says it needs.
        needed: usize,
        /// Bytes actually available.
        got: usize,
    },
    /// Bytes were left over after the declared structure was read.
    TrailingBytes {
        /// Bytes left over.
        extra: usize,
    },
    /// An id sequence was not in canonical order.
    NonCanonicalOrder {
        /// Which sequence was wrong.
        kind: OrderKind,
        /// Index of the offending entry.
        index: usize,
    },
    /// A cell name was not valid UTF-8.
    NonUtf8Name {
        /// Index of the offending cell.
        index: usize,
    },
    /// A lane edit named a degenerate region.
    BadEdit {
        /// Index of the offending edit.
        index: usize,
    },
    /// The tombstone trailer was present but malformed.
    BadTombstoneTrailer,
    /// A tombstone trailer named a cell that is not in the body.
    UnknownTombstoneCell {
        /// Index of the offending trailer entry.
        index: usize,
    },
    /// Bound receipt bytes were not a canonical forget-cert receipt, or
    /// the receipt target did not match the tombstone record.
    BadReceipt {
        /// Index of the offending trailer entry.
        index: usize,
    },
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            DecodeError::BadMagic => f.write_str("bad magic bytes"),
            DecodeError::BadVersion => f.write_str("unsupported version"),
            DecodeError::ShortInput { needed, got } => {
                write!(f, "input too short: needed {needed} bytes, got {got}")
            }
            DecodeError::TrailingBytes { extra } => {
                write!(f, "{extra} trailing bytes after the declared structure")
            }
            DecodeError::NonCanonicalOrder { kind, index } => {
                write!(f, "canonical order broken at index {index}: {kind:?}")
            }
            DecodeError::NonUtf8Name { index } => {
                write!(f, "cell name at index {index} is not valid UTF-8")
            }
            DecodeError::BadEdit { index } => {
                write!(f, "lane edit at index {index} names a degenerate region")
            }
            DecodeError::BadTombstoneTrailer => f.write_str("malformed tombstone trailer"),
            DecodeError::UnknownTombstoneCell { index } => {
                write!(
                    f,
                    "tombstone trailer names an unknown cell at index {index}"
                )
            }
            DecodeError::BadReceipt { index } => {
                write!(f, "tombstone receipt at index {index} is not canonical")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// A bounds-checked big-endian reader.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.pos + n > self.bytes.len() {
            return Err(DecodeError::ShortInput {
                needed: n,
                got: self.bytes.len() - self.pos,
            });
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let mut b = [0u8; 4];
        b.copy_from_slice(self.take(4)?);
        Ok(u32::from_be_bytes(b))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let mut b = [0u8; 8];
        b.copy_from_slice(self.take(8)?);
        Ok(u64::from_be_bytes(b))
    }
}

impl MemoryStore {
    /// The canonical encoding of this store: magic, version, cell count,
    /// clock, then one cell block per cell in ascending name order.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&(self.cells.len() as u64).to_be_bytes());
        out.extend_from_slice(&self.clock.raw().to_be_bytes());
        for cell in self.cells.values() {
            encode_cell(&mut out, cell);
        }
        encode_tombstone_trailer(&mut out, self);
        out
    }

    /// Rebuild a store from its canonical encoding.
    ///
    /// The device label is not part of the encoding (it is a receipt-side
    /// identity); the rebuilt store carries [`RESTORED_DEVICE`]. Every
    /// canonical-order invariant is enforced, so a hand-reordered or
    /// truncated image is refused with a typed error rather than guessed.
    pub fn from_bytes(bytes: &[u8]) -> Result<MemoryStore, DecodeError> {
        let mut cur = Cursor::new(bytes);
        if cur.take(4)? != MAGIC {
            return Err(DecodeError::BadMagic);
        }
        if cur.u8()? != VERSION {
            return Err(DecodeError::BadVersion);
        }
        let cell_count = cur.u64()?;
        let clock = HlcWord::from_raw(cur.u64()?);

        let mut cells: BTreeMap<String, MemoryCell> = BTreeMap::new();
        let mut prev_name: Option<&str> = None;
        for i in 0..cell_count {
            let name_len = cur.u32()? as usize;
            let name_bytes = cur.take(name_len)?;
            let name = std::str::from_utf8(name_bytes)
                .map_err(|_| DecodeError::NonUtf8Name { index: i as usize })?;
            if let Some(prev) = prev_name {
                if prev >= name {
                    return Err(DecodeError::NonCanonicalOrder {
                        kind: OrderKind::CellName,
                        index: i as usize,
                    });
                }
            }
            prev_name = Some(name);

            let obs_count = cur.u64()?;
            let mut observations = ActorCounts::new();
            let mut prev_actor: Option<u64> = None;
            for j in 0..obs_count {
                let actor = cur.u64()?;
                let count = cur.u64()?;
                let last_seen = cur.u64()?;
                if let Some(pa) = prev_actor {
                    if pa >= actor {
                        return Err(DecodeError::NonCanonicalOrder {
                            kind: OrderKind::ObservationActor,
                            index: j as usize,
                        });
                    }
                }
                prev_actor = Some(actor);
                observations.add(actor, count);
                observations.note_seen(actor, HlcWord::from_raw(last_seen));
            }

            let ts = HlcWord::from_raw(cur.u64()?);
            let value_actor = cur.u64()?;
            let mut digest = [0u8; 32];
            digest.copy_from_slice(cur.take(32)?);
            let value = LwwCell::new(ts, value_actor, digest);

            let lane_count = cur.u64()?;
            let mut edits: Vec<Edit> = Vec::new();
            for j in 0..lane_count {
                let offset = cur.u64()?;
                let len = cur.u64()?;
                let mut edit_digest = [0u8; 32];
                edit_digest.copy_from_slice(cur.take(32)?);
                let actor = cur.u32()?;
                let seq = cur.u64()?;
                if Region::new(offset, len).is_err() {
                    return Err(DecodeError::BadEdit { index: j as usize });
                }
                let edit = Edit {
                    offset,
                    len,
                    value_digest: edit_digest,
                    actor,
                    seq,
                };
                if let Some(prev) = edits.last() {
                    if prev.cmp_key(&edit) != core::cmp::Ordering::Less {
                        return Err(DecodeError::NonCanonicalOrder {
                            kind: OrderKind::LaneEdit,
                            index: j as usize,
                        });
                    }
                }
                edits.push(edit);
            }
            let lane = tensor_region_merge::Lane::from_edits(&edits)
                .expect("edits were region-validated and order-checked above");

            cells.insert(
                name.to_string(),
                MemoryCell::from_parts(name.to_string(), observations, value, lane, Vec::new()),
            );
        }

        if cur.pos != bytes.len() {
            if bytes.len() - cur.pos >= TOMBSTONE_MAGIC.len()
                && &bytes[cur.pos..cur.pos + TOMBSTONE_MAGIC.len()] == TOMBSTONE_MAGIC
            {
                decode_tombstone_trailer(&mut cur, &mut cells)?;
            } else {
                return Err(DecodeError::TrailingBytes {
                    extra: bytes.len() - cur.pos,
                });
            }
        }
        if cur.pos != bytes.len() {
            return Err(DecodeError::TrailingBytes {
                extra: bytes.len() - cur.pos,
            });
        }

        Ok(MemoryStore::from_restored(cells, clock))
    }
}

fn encode_tombstone_trailer(out: &mut Vec<u8>, store: &MemoryStore) {
    let tombstoned: Vec<&MemoryCell> = store
        .cells
        .values()
        .filter(|cell| cell.is_tombstoned())
        .collect();
    if tombstoned.is_empty() {
        return;
    }
    out.extend_from_slice(TOMBSTONE_MAGIC);
    out.extend_from_slice(&(tombstoned.len() as u32).to_be_bytes());
    for cell in tombstoned {
        let name = cell.name().as_bytes();
        out.extend_from_slice(&(name.len() as u32).to_be_bytes());
        out.extend_from_slice(name);
        let records = cell.tombstones();
        out.extend_from_slice(&(records.len() as u32).to_be_bytes());
        for record in records {
            out.extend_from_slice(&record.ts().raw().to_be_bytes());
            out.extend_from_slice(&record.actor().to_be_bytes());
            out.extend_from_slice(&record.target_digest());
            match record.receipt_bytes() {
                None => out.extend_from_slice(&0u32.to_be_bytes()),
                Some(bytes) => {
                    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    out.extend_from_slice(bytes);
                }
            }
        }
    }
}

fn decode_tombstone_trailer(
    cur: &mut Cursor<'_>,
    cells: &mut BTreeMap<String, MemoryCell>,
) -> Result<(), DecodeError> {
    let magic = cur.take(TOMBSTONE_MAGIC.len())?;
    if magic != TOMBSTONE_MAGIC {
        return Err(DecodeError::BadTombstoneTrailer);
    }
    let count = cur.u32()?;
    if count == 0 {
        return Err(DecodeError::BadTombstoneTrailer);
    }
    let mut prev_name: Option<String> = None;
    for i in 0..count {
        let name_len = cur.u32()? as usize;
        let name_bytes = cur.take(name_len)?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| DecodeError::NonUtf8Name { index: i as usize })?;
        if let Some(prev) = prev_name.as_deref() {
            if prev >= name {
                return Err(DecodeError::NonCanonicalOrder {
                    kind: OrderKind::TombstoneName,
                    index: i as usize,
                });
            }
        }
        prev_name = Some(name.to_string());
        let record_count = cur.u32()?;
        if record_count == 0 {
            return Err(DecodeError::BadTombstoneTrailer);
        }
        let mut records: Vec<TombstoneRecord> = Vec::new();
        for _ in 0..record_count {
            let ts = HlcWord::from_raw(cur.u64()?);
            let actor = cur.u64()?;
            let mut target = [0u8; 32];
            target.copy_from_slice(cur.take(32)?);
            let receipt_len = cur.u32()? as usize;
            let receipt = if receipt_len == 0 {
                None
            } else {
                let bytes = cur.take(receipt_len)?.to_vec();
                let decoded = ErasureReceipt::from_bytes(&bytes)
                    .map_err(|_| DecodeError::BadReceipt { index: i as usize })?;
                if decoded.to_bytes() != bytes || decoded.target_digest != target {
                    return Err(DecodeError::BadReceipt { index: i as usize });
                }
                Some(bytes)
            };
            records.push(TombstoneRecord::new(ts, actor, target, receipt));
        }
        if !records_are_canonical(&records) {
            return Err(DecodeError::NonCanonicalOrder {
                kind: OrderKind::TombstoneRecord,
                index: i as usize,
            });
        }
        let cell = cells
            .get_mut(name)
            .ok_or(DecodeError::UnknownTombstoneCell { index: i as usize })?;
        if cell.is_tombstoned() {
            return Err(DecodeError::BadTombstoneTrailer);
        }
        cell.set_tombstones(records);
    }
    Ok(())
}

fn encode_cell(out: &mut Vec<u8>, cell: &MemoryCell) {
    let name = cell.name().as_bytes();
    out.extend_from_slice(&(name.len() as u32).to_be_bytes());
    out.extend_from_slice(name);

    let lanes: Vec<(u64, ActorLane)> = cell.observations().iter().collect();
    out.extend_from_slice(&(lanes.len() as u64).to_be_bytes());
    for (actor, lane) in &lanes {
        out.extend_from_slice(&actor.to_be_bytes());
        out.extend_from_slice(&lane.count.to_be_bytes());
        out.extend_from_slice(&lane.last_seen.raw().to_be_bytes());
    }

    match cell.register_winner() {
        None => {
            out.extend_from_slice(&0u64.to_be_bytes());
            out.extend_from_slice(&0u64.to_be_bytes());
            out.extend_from_slice(&[0u8; 32]);
        }
        Some((ts, actor, digest)) => {
            out.extend_from_slice(&ts.raw().to_be_bytes());
            out.extend_from_slice(&actor.to_be_bytes());
            out.extend_from_slice(&digest);
        }
    }

    let edits = cell.lane().edits();
    out.extend_from_slice(&(edits.len() as u64).to_be_bytes());
    for e in edits {
        out.extend_from_slice(&e.offset.to_be_bytes());
        out.extend_from_slice(&e.len.to_be_bytes());
        out.extend_from_slice(&e.value_digest);
        out.extend_from_slice(&e.actor.to_be_bytes());
        out.extend_from_slice(&e.seq.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MemoryStore {
        use weight_lattice::HlcWord as W;
        let mut s = MemoryStore::new("unit");
        let e1 = Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap();
        s.write("alpha", W::new(1_000, 0), e1).unwrap();
        let e2 = Edit::new(64, 16, [0xBB; 32], 2, 1).unwrap();
        s.write("beta", W::new(2_000, 0), e2).unwrap();
        s.observe("gamma", 3, W::new(3_000, 0));
        s
    }

    #[test]
    fn round_trip_is_exact() {
        let s = sample();
        let bytes = s.to_bytes();
        let back = MemoryStore::from_bytes(&bytes).unwrap();
        assert_eq!(back.to_bytes(), bytes);
        assert_eq!(back.digest(), s.digest());
    }

    #[test]
    fn encoding_starts_with_magic_and_version() {
        let bytes = sample().to_bytes();
        assert_eq!(&bytes[..4], b"MLAT");
        assert_eq!(bytes[4], 1);
    }

    #[test]
    fn bad_magic_and_version_are_refused() {
        let mut bytes = sample().to_bytes();
        bytes[0] = b'X';
        assert!(matches!(
            MemoryStore::from_bytes(&bytes),
            Err(DecodeError::BadMagic)
        ));
        let mut bytes = sample().to_bytes();
        bytes[4] = 2;
        assert!(matches!(
            MemoryStore::from_bytes(&bytes),
            Err(DecodeError::BadVersion)
        ));
    }

    #[test]
    fn truncated_and_padded_inputs_are_refused() {
        let bytes = sample().to_bytes();
        let mut short = bytes.clone();
        short.pop();
        assert!(matches!(
            MemoryStore::from_bytes(&short),
            Err(DecodeError::ShortInput { .. })
        ));
        let mut padded = bytes.clone();
        padded.push(0);
        assert!(matches!(
            MemoryStore::from_bytes(&padded),
            Err(DecodeError::TrailingBytes { extra: 1 })
        ));
    }

    #[test]
    fn empty_store_round_trips() {
        let s = MemoryStore::new("empty");
        let bytes = s.to_bytes();
        let back = MemoryStore::from_bytes(&bytes).unwrap();
        assert_eq!(back.cell_count(), 0);
        assert_eq!(back.to_bytes(), bytes);
    }
}
