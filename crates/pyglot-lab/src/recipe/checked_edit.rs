//! Snapshot-bound byte edits with deterministic, all-or-nothing validation.
//!
//! A snapshot's diagnostic counter/address are never its identity: identity is
//! `Arc::ptr_eq` on the immutable source buffer, and hashes are never authoritative.
//! Exact duplicate edits are coalesced by snapshot, range, expected bytes, and
//! replacement; provenance is retained separately. Distinct overlapping edits,
//! same-point insertions, and insertions touching a replacement range conflict.
//! No order is applied while those conflicts reject. If explicit insertion ordering
//! is opted into later, its total order must be `(range.start, edit-sequence ordinal)`.

use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_SNAPSHOT_ORDINAL: AtomicU64 = AtomicU64::new(1);

/// One immutable source-buffer instance. Cloning a handle preserves identity;
/// constructing a new snapshot from equal bytes does not.
#[derive(Clone)]
pub(crate) struct SourceSnapshot {
    buffer: Arc<str>,
    diagnostic_ordinal: u64,
}

impl SourceSnapshot {
    pub(crate) fn new(source: impl Into<Arc<str>>) -> Self {
        let diagnostic_ordinal = NEXT_SNAPSHOT_ORDINAL
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |ordinal| {
                ordinal.checked_add(1)
            })
            .unwrap_or(u64::MAX);
        Self {
            buffer: source.into(),
            diagnostic_ordinal,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.buffer
    }

    pub(crate) fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.buffer, &other.buffer)
    }
}

impl fmt::Debug for SourceSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let address = Arc::as_ptr(&self.buffer) as *const () as usize;
        write!(
            formatter,
            "SourceSnapshot{{ordinal={}, buffer=0x{address:x}, bytes={}}}",
            self.diagnostic_ordinal,
            self.buffer.len()
        )
    }
}

/// A replacement bound to one exact source snapshot and its expected old bytes.
#[derive(Clone, Debug)]
pub(crate) struct CheckedEdit {
    snapshot: SourceSnapshot,
    range: Range<usize>,
    expected_bytes: Vec<u8>,
    replacement: String,
}

impl CheckedEdit {
    pub(crate) fn new(
        snapshot: SourceSnapshot,
        range: Range<usize>,
        expected_bytes: Vec<u8>,
        replacement: String,
    ) -> Self {
        Self {
            snapshot,
            range,
            expected_bytes,
            replacement,
        }
    }

    /// Check snapshot identity, byte-range validity, UTF-8 boundaries, and exact old bytes.
    pub(crate) fn validate(&self, snapshot: &SourceSnapshot) -> Result<(), CheckedEditError> {
        if !self.snapshot.same_instance(snapshot) {
            return Err(CheckedEditError::SnapshotMismatch);
        }
        if self.range.start > self.range.end {
            return Err(CheckedEditError::ReversedRange);
        }
        let source = snapshot.text();
        if self.range.end > source.len() {
            return Err(CheckedEditError::OutOfSnapshot);
        }
        if !source.is_char_boundary(self.range.start) || !source.is_char_boundary(self.range.end) {
            return Err(CheckedEditError::NotCharBoundary);
        }
        if self.expected_bytes.len() != self.range.end - self.range.start {
            return Err(CheckedEditError::ExpectedLengthMismatch);
        }
        if source.as_bytes().get(self.range.clone()) != Some(self.expected_bytes.as_slice()) {
            return Err(CheckedEditError::StaleExpectedSlice);
        }
        Ok(())
    }

    pub(crate) fn range(&self) -> &Range<usize> {
        &self.range
    }

    pub(crate) fn expected_bytes(&self) -> &[u8] {
        &self.expected_bytes
    }

    pub(crate) fn replacement(&self) -> &str {
        &self.replacement
    }

    fn identical_content(&self, other: &Self) -> bool {
        self.snapshot.same_instance(&other.snapshot)
            && self.range == other.range
            && self.expected_bytes == other.expected_bytes
            && self.replacement == other.replacement
    }
}

/// Stable error categories; consumers map these codes to their own protocols.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CheckedEditError {
    SnapshotMismatch,
    ReversedRange,
    OutOfSnapshot,
    NotCharBoundary,
    ExpectedLengthMismatch,
    StaleExpectedSlice,
    OverlappingEdits,
    SamePointInsertionCollision,
    InsertionBoundaryCollision,
}

impl CheckedEditError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::SnapshotMismatch => "snapshot_mismatch",
            Self::ReversedRange => "reversed_range",
            Self::OutOfSnapshot => "out_of_snapshot",
            Self::NotCharBoundary => "not_char_boundary",
            Self::ExpectedLengthMismatch => "expected_length_mismatch",
            Self::StaleExpectedSlice => "stale_expected_slice",
            Self::OverlappingEdits => "overlapping_edits",
            Self::SamePointInsertionCollision => "same_point_insertion_collision",
            Self::InsertionBoundaryCollision => "insertion_boundary_collision",
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::SnapshotMismatch => "edit belongs to a different source snapshot",
            Self::ReversedRange => "edit range starts after it ends",
            Self::OutOfSnapshot => "edit range extends beyond the source snapshot",
            Self::NotCharBoundary => "edit range is not aligned to UTF-8 character boundaries",
            Self::ExpectedLengthMismatch => "expected bytes do not cover the complete edit range",
            Self::StaleExpectedSlice => "expected bytes do not match the source snapshot",
            Self::OverlappingEdits => "edit batch contains overlapping replacements",
            Self::SamePointInsertionCollision => {
                "distinct insertions target the same byte coordinate"
            }
            Self::InsertionBoundaryCollision => {
                "insertion touches or lies inside a replacement range"
            }
        }
    }
}

impl fmt::Display for CheckedEditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for CheckedEditError {}

/// A fully checked set of unique edits and their input proposal ordinals.
#[derive(Debug)]
pub(crate) struct EditSet {
    snapshot: SourceSnapshot,
    edits: Vec<CheckedEdit>,
    origins: Vec<Vec<usize>>,
}

impl EditSet {
    /// Validate every proposal, coalesce exact duplicates, then reject conflicts as a set.
    pub(crate) fn validate(
        snapshot: &SourceSnapshot,
        proposals: &[CheckedEdit],
    ) -> Result<Self, CheckedEditError> {
        let mut ordered = Vec::with_capacity(proposals.len());
        for (ordinal, proposal) in proposals.iter().enumerate() {
            proposal.validate(snapshot)?;
            ordered.push((proposal.clone(), ordinal));
        }
        // Sorting by complete content groups only exact duplicates; the equality key
        // includes both expected bytes and replacement text, never proposal provenance.
        ordered.sort_by(|(left, left_ordinal), (right, right_ordinal)| {
            left.range
                .start
                .cmp(&right.range.start)
                .then_with(|| left.range.end.cmp(&right.range.end))
                .then_with(|| left.expected_bytes.cmp(&right.expected_bytes))
                .then_with(|| left.replacement.cmp(&right.replacement))
                .then_with(|| left_ordinal.cmp(right_ordinal))
        });
        let mut unique: Vec<(CheckedEdit, Vec<usize>)> = Vec::new();
        for (proposal, ordinal) in ordered {
            if let Some((prior, origins)) = unique.last_mut() {
                if prior.identical_content(&proposal) {
                    origins.push(ordinal);
                    continue;
                }
            }
            unique.push((proposal, vec![ordinal]));
        }
        unique.sort_by_key(|(edit, origins)| (edit.range.start, origins[0]));

        let mut previous_nonempty: Option<&Range<usize>> = None;
        let mut previous_insertion: Option<&Range<usize>> = None;
        for (edit, _) in &unique {
            let range = &edit.range;
            if range.start == range.end {
                if previous_insertion.is_some_and(|prior| prior.start == range.start) {
                    return Err(CheckedEditError::SamePointInsertionCollision);
                }
                if previous_nonempty
                    .is_some_and(|prior| range.start >= prior.start && range.start <= prior.end)
                {
                    return Err(CheckedEditError::InsertionBoundaryCollision);
                }
                previous_insertion = Some(range);
            } else {
                if previous_nonempty.is_some_and(|prior| range.start < prior.end) {
                    return Err(CheckedEditError::OverlappingEdits);
                }
                if previous_insertion.is_some_and(|prior| prior.start == range.start) {
                    return Err(CheckedEditError::InsertionBoundaryCollision);
                }
                previous_nonempty = Some(range);
                previous_insertion = None;
            }
        }

        let (edits, origins): (Vec<_>, Vec<_>) = unique.into_iter().unzip();
        Ok(Self {
            snapshot: snapshot.clone(),
            edits,
            origins,
        })
    }

    pub(crate) fn edits(&self) -> &[CheckedEdit] {
        &self.edits
    }

    pub(crate) fn origins(&self) -> &[Vec<usize>] {
        &self.origins
    }

    /// Produce a new preview buffer; this module has no file-writing operation.
    pub(crate) fn apply(&self) -> String {
        let mut output = self.snapshot.text().to_owned();
        for edit in self.edits.iter().rev() {
            output.replace_range(edit.range.clone(), &edit.replacement);
        }
        output
    }
}

/// Validate and atomically apply proposals to a fresh preview string.
pub(crate) fn apply(
    snapshot: &SourceSnapshot,
    edits: &[CheckedEdit],
) -> Result<String, CheckedEditError> {
    Ok(EditSet::validate(snapshot, edits)?.apply())
}

#[cfg(test)]
mod tests {
    use super::{apply, CheckedEdit, CheckedEditError, EditSet, SourceSnapshot};

    fn edit(
        snapshot: &SourceSnapshot,
        range: std::ops::Range<usize>,
        expected: &[u8],
        replacement: &str,
    ) -> CheckedEdit {
        CheckedEdit::new(
            snapshot.clone(),
            range,
            expected.to_vec(),
            replacement.to_owned(),
        )
    }

    #[test]
    // The reversed range below is the tested input, and the lint level has to be declared here
    // rather than at the assertion: attributes on a statement do not reach tokens inside the
    // expansion of a macro from another crate, which is where `assert_eq!` evaluates its operands.
    #[allow(clippy::reversed_empty_ranges)]
    fn validation_requires_same_snapshot_exact_bytes_bounds_and_utf8_edges() {
        let snapshot = SourceSnapshot::new("aλz".to_owned());
        let same_bytes_new_snapshot = SourceSnapshot::new("aλz".to_owned());
        let foreign = edit(&snapshot, 0..1, b"a", "A");
        assert_eq!(
            foreign.validate(&same_bytes_new_snapshot),
            Err(CheckedEditError::SnapshotMismatch)
        );
        assert!(snapshot.same_instance(&snapshot.clone()));

        assert_eq!(
            edit(&snapshot, 0..9, b"a\xce\xbbz", "x").validate(&snapshot),
            Err(CheckedEditError::OutOfSnapshot)
        );
        assert_eq!(
            edit(&snapshot, 2..3, &[0x9b], "x").validate(&snapshot),
            Err(CheckedEditError::NotCharBoundary)
        );
        assert_eq!(
            edit(&snapshot, 0..1, b"q", "x").validate(&snapshot),
            Err(CheckedEditError::StaleExpectedSlice)
        );
        assert_eq!(
            edit(&snapshot, 0..1, b"", "x").validate(&snapshot),
            Err(CheckedEditError::ExpectedLengthMismatch)
        );
        // A reversed range is the tested input here, not a call-site mistake: validation must
        // refuse it rather than normalize it.
        assert_eq!(
            edit(&snapshot, 2..1, b"", "x").validate(&snapshot),
            Err(CheckedEditError::ReversedRange)
        );
    }

    #[test]
    fn empty_batch_is_neutral_and_disjoint_edits_apply_to_a_preview() {
        let snapshot = SourceSnapshot::new("abcd".to_owned());
        assert_eq!(apply(&snapshot, &[]).unwrap(), "abcd");
        let edits = [
            edit(&snapshot, 1..2, b"b", "B"),
            edit(&snapshot, 3..4, b"d", "D"),
        ];
        assert_eq!(apply(&snapshot, &edits).unwrap(), "aBcD");
    }

    #[test]
    fn exact_duplicate_edits_deduplicate_by_content_and_keep_proposal_origins() {
        let snapshot = SourceSnapshot::new("abc".to_owned());
        let same = edit(&snapshot, 1..2, b"b", "B");
        let set = EditSet::validate(&snapshot, &[same.clone(), same]).unwrap();
        assert_eq!(set.edits().len(), 1);
        assert_eq!(set.origins(), &[vec![0, 1]]);
        assert_eq!(set.apply(), "aBc");
    }

    #[test]
    fn overlaps_and_insertions_have_explicit_conflict_rules() {
        let snapshot = SourceSnapshot::new("abcd".to_owned());
        let overlap = [
            edit(&snapshot, 0..2, b"ab", "X"),
            edit(&snapshot, 1..3, b"bc", "Y"),
        ];
        assert_eq!(
            EditSet::validate(&snapshot, &overlap).unwrap_err(),
            CheckedEditError::OverlappingEdits
        );
        let same_range_different_replacement = [
            edit(&snapshot, 0..2, b"ab", "X"),
            edit(&snapshot, 0..2, b"ab", "Y"),
        ];
        assert_eq!(
            EditSet::validate(&snapshot, &same_range_different_replacement).unwrap_err(),
            CheckedEditError::OverlappingEdits
        );

        let same_point = [
            edit(&snapshot, 2..2, b"", "X"),
            edit(&snapshot, 2..2, b"", "Y"),
        ];
        assert_eq!(
            EditSet::validate(&snapshot, &same_point).unwrap_err(),
            CheckedEditError::SamePointInsertionCollision
        );
        let insertion_at_boundary = [
            edit(&snapshot, 0..2, b"ab", "X"),
            edit(&snapshot, 2..2, b"", "Y"),
        ];
        assert_eq!(
            EditSet::validate(&snapshot, &insertion_at_boundary).unwrap_err(),
            CheckedEditError::InsertionBoundaryCollision
        );
        let duplicate_insert = [
            edit(&snapshot, 2..2, b"", "X"),
            edit(&snapshot, 2..2, b"", "X"),
        ];
        assert_eq!(apply(&snapshot, &duplicate_insert).unwrap(), "abXcd");
    }
}
