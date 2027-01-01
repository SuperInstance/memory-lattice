//! The memory cell: one named agent-memory entry, backed by composed
//! join cells.
//!
//! A [`MemoryCell`] holds three lattice fields, each an idempotent,
//! commutative, associative join over `weight-lattice` / `tensor-region-merge`:
//!
//! | Field | Cell | Join |
//! |---|---|---|
//! | `observations` | [`ActorCounts`] | per-actor grow-only Or-set: per-lane max, never a sum |
//! | `value` | [`LwwCell<[u8; 32]>`] | greatest `(ts, actor, digest)` key wins |
//! | `lane` | [`Lane`] | set union of region edits, canonical order |
//! | `tombstones` | grow-only set | set union of tombstone records; once non-empty, the cell stays deleted |
//!
//! The join of two cells is the field-wise join, so it inherits the
//! semilattice laws: merge order cannot change the result. A tombstone
//! wins over a live write: merge never resurrects a tombstoned cell.

use std::string::String;

use tensor_region_merge::{Base, ConflictReport, Edit, Lane, MergeResult};
use weight_lattice::{ActorCounts, HlcWord, JoinSemilattice, LwwCell};

use crate::error::CellError;
use crate::tombstone::{insert_record, union_records, TombstoneRecord};

/// A named agent-memory entry.
///
/// The name is the canonical key: cells live in a store sorted by name, and
/// the canonical encoding writes cells in ascending name order, so one state
/// has exactly one byte string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryCell {
    name: String,
    /// The per-actor Or-set of observations: which actors recorded this
    /// memory, how many times, and when each was last seen. Join takes the
    /// per-lane maximum, so an actor's observations never disappear.
    observations: ActorCounts,
    /// The last-writer-wins content register: the greatest
    /// `(ts, actor, digest)` key wins. The key is a total order, so
    /// concurrent writes resolve deterministically.
    value: LwwCell<[u8; 32]>,
    /// The region-edit lane: the set union of every region edit ever
    /// recorded for this memory. Feeds [`tensor_region_merge::merge`] for
    /// deterministic conflict provenance.
    lane: Lane,
    /// Grow-only tombstone records. Empty means the cell is live.
    tombstones: Vec<TombstoneRecord>,
}

impl MemoryCell {
    /// Rebuild a cell from decoded parts (canonical encoding only).
    pub(crate) fn from_parts(
        name: String,
        observations: ActorCounts,
        value: LwwCell<[u8; 32]>,
        lane: Lane,
        tombstones: Vec<TombstoneRecord>,
    ) -> Self {
        Self {
            name,
            observations,
            value,
            lane,
            tombstones,
        }
    }

    /// The bottom cell for `name`: nothing observed, no value, no edits,
    /// not tombstoned.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            observations: ActorCounts::new(),
            value: LwwCell::new(HlcWord::default(), 0, [0u8; 32]),
            lane: Lane::new(),
            tombstones: Vec::new(),
        }
    }

    /// The canonical key.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// True when at least one tombstone record is present.
    pub fn is_tombstoned(&self) -> bool {
        !self.tombstones.is_empty()
    }

    /// The tombstone records, canonical order.
    pub fn tombstones(&self) -> &[TombstoneRecord] {
        &self.tombstones
    }

    /// Record that `actor` observed this memory at `ts`.
    ///
    /// Grow-only: the actor's lane count rises and its last-seen word only
    /// ever grows. A tombstoned cell ignores the observation; use
    /// [`try_record_observation`](Self::try_record_observation) to see the
    /// refusal.
    pub fn record_observation(&mut self, actor: u32, ts: HlcWord) {
        let _ = self.try_record_observation(actor, ts);
    }

    /// Record an observation, refusing a tombstoned cell.
    pub fn try_record_observation(&mut self, actor: u32, ts: HlcWord) -> Result<(), CellError> {
        if self.is_tombstoned() {
            return Err(CellError::Tombstoned);
        }
        self.observations.add(actor as u64, 1);
        self.observations.note_seen(actor as u64, ts);
        Ok(())
    }

    /// Record a region write: the edit joins the lane, the content digest
    /// joins the LWW register, and `edit.actor` is recorded as an observer.
    ///
    /// `edit` must be well formed (built with [`Edit::new`]); a degenerate
    /// region is refused with [`CellError::Edit`]. A tombstoned cell is
    /// refused with [`CellError::Tombstoned`] and is not mutated.
    ///
    /// 0.1.0 returned `Result<(), EditError>`. The move to [`CellError`] is
    /// disclosed in RESULTS.md: a tombstone refusal is not an edit error.
    pub fn write(&mut self, ts: HlcWord, edit: Edit) -> Result<(), CellError> {
        if self.is_tombstoned() {
            return Err(CellError::Tombstoned);
        }
        let one = Lane::from_edits(core::slice::from_ref(&edit)).map_err(CellError::Edit)?;
        self.lane = self.lane.union(&one);
        self.value
            .join(&LwwCell::new(ts, edit.actor as u64, edit.value_digest));
        self.observations.add(edit.actor as u64, 1);
        self.observations.note_seen(edit.actor as u64, ts);
        Ok(())
    }

    /// Record a content write without a region edit: the digest joins the
    /// LWW register and `actor` is recorded as an observer.
    ///
    /// A tombstoned cell ignores the write; use
    /// [`try_set_value`](Self::try_set_value) to see the refusal.
    pub fn set_value(&mut self, actor: u32, ts: HlcWord, digest: [u8; 32]) {
        let _ = self.try_set_value(actor, ts, digest);
    }

    /// Record a content write, refusing a tombstoned cell.
    pub fn try_set_value(
        &mut self,
        actor: u32,
        ts: HlcWord,
        digest: [u8; 32],
    ) -> Result<(), CellError> {
        if self.is_tombstoned() {
            return Err(CellError::Tombstoned);
        }
        self.value.join(&LwwCell::new(ts, actor as u64, digest));
        self.observations.add(actor as u64, 1);
        self.observations.note_seen(actor as u64, ts);
        Ok(())
    }

    /// Mark this cell tombstoned. The live register is left in place so the
    /// join of the underlying fields stays convergent; [`value`](Self::value)
    /// stops returning it.
    ///
    /// The recorded target is the live register digest, or the digest
    /// already recorded on an existing tombstone. A later join may move the
    /// underlying register; the tombstone keeps the digest recorded at
    /// delete time.
    ///
    /// `receipt` is canonical forget-cert receipt bytes, or `None` for an
    /// unreceipted delete. Returns whether the tombstone set grew.
    pub fn apply_tombstone(&mut self, actor: u32, ts: HlcWord, receipt: Option<Vec<u8>>) -> bool {
        let target = if let Some(record) = self.tombstones.first() {
            record.target_digest()
        } else {
            self.register_digest().unwrap_or([0u8; 32])
        };
        self.apply_tombstone_for_target(actor, ts, target, receipt)
    }

    /// Mark this cell tombstoned against an explicit target digest.
    pub(crate) fn apply_tombstone_for_target(
        &mut self,
        actor: u32,
        ts: HlcWord,
        target: [u8; 32],
        receipt: Option<Vec<u8>>,
    ) -> bool {
        insert_record(
            &mut self.tombstones,
            TombstoneRecord::new(ts, actor as u64, target, receipt),
        )
    }

    /// Join another cell into this one: the field-wise join.
    ///
    /// Idempotent, commutative and associative, because every field is.
    /// Tombstone records union. A tombstoned cell stays tombstoned.
    pub fn join(&mut self, other: &Self) {
        self.observations.join(&other.observations);
        self.value.join(&other.value);
        let merged = self.lane.union(&other.lane);
        self.lane = merged;
        union_records(&mut self.tombstones, &other.tombstones);
    }

    /// Join another cell and report whether this cell changed.
    pub fn changed_by(&mut self, other: &Self) -> bool {
        let obs_changed = self.observations.join_changed(&other.observations);
        let value_changed = self.value.join_changed(&other.value);
        let merged = self.lane.union(&other.lane);
        let lane_changed = merged != self.lane;
        self.lane = merged;
        let tomb_changed = union_records(&mut self.tombstones, &other.tombstones);
        obs_changed || value_changed || lane_changed || tomb_changed
    }

    /// True when nothing was ever recorded (the bottom of the lattice).
    /// A tombstoned cell is not bottom.
    pub fn is_bottom(&self) -> bool {
        self.observations.is_empty()
            && self.value.is_bottom()
            && self.lane.is_empty()
            && self.tombstones.is_empty()
    }

    /// The winning content digest, or `None` when no value was ever written
    /// or the cell is tombstoned.
    pub fn value(&self) -> Option<[u8; 32]> {
        if self.is_tombstoned() || self.value.is_bottom() {
            None
        } else {
            Some(*self.value.value())
        }
    }

    /// The winning register key `(ts, actor, digest)`, or `None` when the
    /// register is bottom or the cell is tombstoned.
    pub fn winner(&self) -> Option<(HlcWord, u64, [u8; 32])> {
        if self.is_tombstoned() {
            None
        } else {
            self.register_winner()
        }
    }

    /// The underlying LWW winner, including after a tombstone. Encoding
    /// uses this so the pre-delete register still round-trips.
    pub(crate) fn register_winner(&self) -> Option<(HlcWord, u64, [u8; 32])> {
        if self.value.is_bottom() {
            None
        } else {
            Some((self.value.ts(), self.value.actor(), *self.value.value()))
        }
    }

    /// The underlying content digest, including after a tombstone.
    pub(crate) fn register_digest(&self) -> Option<[u8; 32]> {
        self.register_winner().map(|(_, _, digest)| digest)
    }

    /// The per-actor observation Or-set.
    pub fn observations(&self) -> &ActorCounts {
        &self.observations
    }

    /// The region-edit lane.
    pub fn lane(&self) -> &Lane {
        &self.lane
    }

    /// The deterministic merge of this cell's lane with `other`'s, for
    /// conflict provenance.
    ///
    /// Returns `None` when either lane is empty (nothing to conflict over);
    /// otherwise the [`tensor_region_merge::merge`] outcome over the union of
    /// the two lanes — a pure function of that union, so the conflict report
    /// is the same whichever side asks.
    pub fn merge_result_with(&self, other: &Self) -> Option<MergeResult> {
        if self.lane.is_empty() || other.lane.is_empty() {
            return None;
        }
        let base = Base::new(&[]).expect("empty base has no regions to validate");
        Some(tensor_region_merge::merge(&base, &self.lane, &other.lane))
    }

    /// The conflict report of [`merge_result_with`](Self::merge_result_with),
    /// when at least one pair of edits conflicted.
    pub fn conflicts_with(&self, other: &Self) -> Option<ConflictReport> {
        self.merge_result_with(other)
            .filter(|r| r.is_conflicted())
            .map(|r| match r {
                MergeResult::Merged(_) => unreachable!("filtered to conflicted results"),
                MergeResult::Conflict(c) => c,
            })
    }

    /// Replace the tombstone set (canonical encoding only).
    pub(crate) fn set_tombstones(&mut self, tombstones: Vec<TombstoneRecord>) {
        self.tombstones = tombstones;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Edit;

    fn ts(millis: u64, counter: u32) -> HlcWord {
        HlcWord::new(millis, counter)
    }

    #[test]
    fn bottom_cell_is_bottom() {
        let c = MemoryCell::new("fact");
        assert!(c.is_bottom());
        assert_eq!(c.value(), None);
        assert_eq!(c.winner(), None);
    }

    #[test]
    fn write_sets_value_observation_and_lane() {
        let mut c = MemoryCell::new("fact");
        let edit = Edit::new(0, 64, [0xAA; 32], 7, 1).unwrap();
        c.write(ts(1_000, 0), edit).unwrap();
        assert!(!c.is_bottom());
        assert_eq!(c.value(), Some([0xAA; 32]));
        assert_eq!(c.winner(), Some((ts(1_000, 0), 7, [0xAA; 32])));
        assert_eq!(c.observations().count(7), 1);
        assert_eq!(c.lane().len(), 1);
    }

    #[test]
    fn degenerate_regions_are_refused() {
        let mut c = MemoryCell::new("fact");
        // Zero-length regions cannot even be built.
        assert!(Edit::new(0, 0, [0xAA; 32], 1, 1).is_err());
        // A hand-built zero-length edit is refused by write too.
        let bad = Edit {
            offset: 0,
            len: 0,
            value_digest: [0xAA; 32],
            actor: 1,
            seq: 1,
        };
        assert!(c.write(ts(1_000, 0), bad).is_err());
        assert!(c.is_bottom());
    }

    #[test]
    fn join_is_commutative_and_idempotent_on_cells() {
        let mut a = MemoryCell::new("fact");
        let mut b = MemoryCell::new("fact");
        a.write(ts(1_000, 0), Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap())
            .unwrap();
        b.write(ts(2_000, 0), Edit::new(0, 32, [0xBB; 32], 2, 1).unwrap())
            .unwrap();

        let mut ab = a.clone();
        ab.join(&b);
        let mut ba = b.clone();
        ba.join(&a);
        assert_eq!(ab, ba);

        let mut aa = a.clone();
        aa.join(&a.clone());
        assert_eq!(aa, a);
    }

    #[test]
    fn changed_by_reports_cell_change() {
        let mut a = MemoryCell::new("fact");
        let mut b = MemoryCell::new("fact");
        b.write(ts(1_000, 0), Edit::new(0, 32, [0xBB; 32], 2, 1).unwrap())
            .unwrap();
        assert!(a.changed_by(&b));
        assert!(!a.changed_by(&b.clone())); // idempotent re-merge: no change
    }

    #[test]
    fn conflicting_lanes_report_provenance() {
        let mut a = MemoryCell::new("fact");
        let mut b = MemoryCell::new("fact");
        a.write(ts(1_000, 0), Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap())
            .unwrap();
        b.write(ts(1_000, 0), Edit::new(0, 32, [0xBB; 32], 2, 1).unwrap())
            .unwrap();
        let report_ab = a.conflicts_with(&b);
        let report_ba = b.conflicts_with(&a);
        assert!(report_ab.is_some());
        assert_eq!(report_ab, report_ba);
    }

    #[test]
    fn tombstone_hides_value_and_refuses_write() {
        let mut c = MemoryCell::new("fact");
        c.write(ts(1_000, 0), Edit::new(0, 32, [0xAA; 32], 1, 1).unwrap())
            .unwrap();
        assert!(c.apply_tombstone(1, ts(2_000, 0), None));
        assert!(c.is_tombstoned());
        assert_eq!(c.value(), None);
        assert_eq!(c.winner(), None);
        assert_eq!(c.register_digest(), Some([0xAA; 32]));
        let err = c
            .write(ts(3_000, 0), Edit::new(0, 32, [0xBB; 32], 2, 1).unwrap())
            .unwrap_err();
        assert_eq!(err, CellError::Tombstoned);
        assert_eq!(c.register_digest(), Some([0xAA; 32]));
    }
}
