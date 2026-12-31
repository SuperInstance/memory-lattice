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

use std::collections::BTreeMap;
use std::string::String;

use tensor_region_merge::{Edit, Region};
use weight_lattice::{ActorCounts, ActorLane, HlcWord, LwwCell};

use crate::cell::MemoryCell;
use crate::store::MemoryStore;

/// Magic bytes at the start of every encoded store.
pub const MAGIC: [u8; 4] = *b"MLAT";

/// Encoding version this crate writes and reads.
pub const VERSION: u8 = 1;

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
                MemoryCell::from_parts(name.to_string(), observations, value, lane),
            );
        }

        if cur.pos != bytes.len() {
            return Err(DecodeError::TrailingBytes {
                extra: bytes.len() - cur.pos,
            });
        }

        Ok(MemoryStore::from_restored(cells, clock))
    }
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

    match cell.winner() {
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
        use crate::Edit;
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
