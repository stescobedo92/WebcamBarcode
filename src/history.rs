//! Volatile in-memory session history of generated values.
//!
//! The history lives only for the lifetime of a [`SessionHistory`] value.
//! It performs no file or network I/O and stores no wall-clock timestamps:
//! ordering is expressed with a monotonic sequence number instead.
//!
//! Callers are expected to call [`SessionHistory::record`] only after a
//! value has been generated successfully. A duplicate is reported through
//! [`RecordOutcome::Duplicate`] so the UI can warn the user, but recording
//! a duplicate is never an error and must not block generation.

use crate::number::Digits;

/// Maximum number of distinct values retained in a [`SessionHistory`].
///
/// One hundred entries bound the memory footprint to a few kilobytes
/// (each value holds at most `crate::number::MAX_DIGITS` ASCII digits),
/// keep the linear duplicate scan trivially cheap, and still cover a
/// realistic labelling session. When a new distinct value would exceed
/// this capacity, the least recently recorded entry is evicted.
pub const MAX_ENTRIES: usize = 100;

/// One distinct value recorded during the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    /// The validated value, compared by exact string identity:
    /// `"0123"` and `"123"` are different entries.
    pub value: Digits,
    /// Total number of times this value has been recorded, starting at 1.
    pub count: usize,
    /// Sequence number of the most recent recording of this value.
    ///
    /// Sequence numbers are assigned by the owning [`SessionHistory`],
    /// start at 1, and strictly increase for every `record` call over the
    /// lifetime of the history. Entries are always ordered by descending
    /// sequence number.
    pub sequence: u64,
}

/// Outcome of recording a value in a [`SessionHistory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordOutcome {
    /// The value was not present and a new entry was created.
    New,
    /// The value was already present; its entry moved to the front and
    /// its count grew. `count` is the new total, always at least 2.
    Duplicate {
        /// Total number of times the value has been recorded so far.
        count: usize,
    },
}

/// Bounded, volatile, most-recent-first history of generated values.
///
/// Entries are stored in a `Vec` ordered from most to least recently
/// recorded, so [`entries`](Self::entries) can expose them as a single
/// contiguous slice. The bound in [`MAX_ENTRIES`] keeps the O(n) move on
/// insertion negligible.
#[derive(Clone, Debug)]
pub struct SessionHistory {
    entries: Vec<HistoryEntry>,
    next_sequence: u64,
}

impl Default for SessionHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionHistory {
    /// Creates an empty history whose first recorded entry gets sequence 1.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_sequence: 1,
        }
    }

    /// Records a successfully generated value.
    ///
    /// If the exact value (leading zeros included) is already present, no
    /// new row is created: the existing entry's count is incremented, the
    /// entry is refreshed with a new sequence number and moved to the
    /// front, and [`RecordOutcome::Duplicate`] is returned so the caller
    /// can warn without blocking.
    ///
    /// Otherwise a new entry with count 1 is inserted at the front. If the
    /// history then exceeds [`MAX_ENTRIES`], the least recently recorded
    /// (oldest) entry is evicted.
    pub fn record(&mut self, value: &Digits) -> RecordOutcome {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);

        if let Some(position) = self
            .entries
            .iter()
            .position(|entry| entry.value.as_str() == value.as_str())
        {
            let mut entry = self.entries.remove(position);
            entry.count = entry.count.saturating_add(1);
            entry.sequence = sequence;
            let count = entry.count;
            self.entries.insert(0, entry);
            return RecordOutcome::Duplicate { count };
        }

        self.entries.insert(
            0,
            HistoryEntry {
                value: value.clone(),
                count: 1,
                sequence,
            },
        );
        if self.entries.len() > MAX_ENTRIES {
            self.entries.pop();
        }
        RecordOutcome::New
    }

    /// All entries, most recently recorded first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// The entry at `index` in most-recent-first order, if it exists.
    pub fn get(&self, index: usize) -> Option<&HistoryEntry> {
        self.entries.get(index)
    }

    /// Whether the exact string `value` is present in the history.
    ///
    /// The comparison is byte-exact with no trimming or numeric parsing,
    /// so `contains("0123")` does not match an entry for `"123"`, and a
    /// string that is not a valid digit sequence simply returns `false`.
    pub fn contains(&self, value: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.value.as_str() == value)
    }

    /// Removes every entry.
    ///
    /// The sequence counter is intentionally **not** reset: sequence
    /// numbers remain strictly increasing for the whole lifetime of this
    /// history, so a sequence issued before a clear is never reused.
    /// UI code should call this only from an explicit "clear history"
    /// action, never as a side effect of clearing the editor.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of distinct values currently retained (at most [`MAX_ENTRIES`]).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the history currently holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digits(text: &str) -> Digits {
        Digits::parse(text).unwrap()
    }

    fn values(history: &SessionHistory) -> Vec<&str> {
        history
            .entries()
            .iter()
            .map(|entry| entry.value.as_str())
            .collect()
    }

    #[test]
    fn new_history_is_empty() {
        let history = SessionHistory::new();
        assert_eq!(history.len(), 0);
        assert!(history.is_empty());
        assert!(history.entries().is_empty());
        assert_eq!(history.get(0), None);
        assert!(!history.contains("1"));
        assert_eq!(SessionHistory::default().len(), 0);
    }

    #[test]
    fn entries_are_most_recent_first_with_increasing_sequence() {
        let mut history = SessionHistory::new();
        assert_eq!(history.record(&digits("111")), RecordOutcome::New);
        assert_eq!(history.record(&digits("222")), RecordOutcome::New);
        assert_eq!(history.record(&digits("333")), RecordOutcome::New);

        assert_eq!(values(&history), ["333", "222", "111"]);
        assert_eq!(history.len(), 3);
        assert!(!history.is_empty());
        assert_eq!(history.get(0).unwrap().value.as_str(), "333");
        assert_eq!(history.get(0).unwrap().sequence, 3);
        assert_eq!(history.get(1).unwrap().sequence, 2);
        assert_eq!(history.get(2).unwrap().sequence, 1);
        assert_eq!(history.get(3), None);
        assert!(history.entries().iter().all(|entry| entry.count == 1));
        assert!(history.contains("222"));
        assert!(!history.contains("999"));
    }

    #[test]
    fn duplicate_moves_to_front_increments_count_and_refreshes_sequence() {
        let mut history = SessionHistory::new();
        history.record(&digits("111"));
        history.record(&digits("222"));
        history.record(&digits("333"));

        assert_eq!(
            history.record(&digits("111")),
            RecordOutcome::Duplicate { count: 2 }
        );
        assert_eq!(history.len(), 3);
        assert_eq!(values(&history), ["111", "333", "222"]);
        let front = history.get(0).unwrap();
        assert_eq!(front.count, 2);
        assert_eq!(front.sequence, 4);

        // Duplicating the entry already at the front keeps the order and
        // only refreshes count and sequence.
        assert_eq!(
            history.record(&digits("111")),
            RecordOutcome::Duplicate { count: 3 }
        );
        assert_eq!(values(&history), ["111", "333", "222"]);
        assert_eq!(history.get(0).unwrap().count, 3);
        assert_eq!(history.get(0).unwrap().sequence, 5);
        assert_eq!(history.get(1).unwrap().count, 1);
    }

    #[test]
    fn leading_zeros_are_part_of_the_identity() {
        let mut history = SessionHistory::new();
        assert_eq!(history.record(&digits("123")), RecordOutcome::New);
        assert_eq!(history.record(&digits("0123")), RecordOutcome::New);
        assert_eq!(history.record(&digits("00123")), RecordOutcome::New);

        assert_eq!(history.len(), 3);
        assert_eq!(values(&history), ["00123", "0123", "123"]);
        assert!(history.contains("0123"));
        assert!(history.contains("123"));
        assert!(!history.contains("000123"));
        assert!(!history.contains(""));
        assert!(!history.contains("12a3"));

        assert_eq!(
            history.record(&digits("0123")),
            RecordOutcome::Duplicate { count: 2 }
        );
        assert_eq!(values(&history), ["0123", "00123", "123"]);
        assert_eq!(history.get(2).unwrap().count, 1);
    }

    #[test]
    fn eviction_at_the_limit_and_one_past_it() {
        let mut history = SessionHistory::new();
        for index in 0..MAX_ENTRIES {
            assert_eq!(
                history.record(&digits(&format!("{index:04}"))),
                RecordOutcome::New
            );
        }
        assert_eq!(history.len(), MAX_ENTRIES);
        assert!(history.contains("0000"));
        assert_eq!(history.get(MAX_ENTRIES - 1).unwrap().value.as_str(), "0000");
        assert_eq!(history.get(0).unwrap().sequence, MAX_ENTRIES as u64);

        // The (MAX_ENTRIES + 1)-th distinct value evicts the oldest one.
        assert_eq!(history.record(&digits("9999")), RecordOutcome::New);
        assert_eq!(history.len(), MAX_ENTRIES);
        assert!(!history.contains("0000"));
        assert!(history.contains("0001"));
        assert_eq!(history.get(0).unwrap().value.as_str(), "9999");
        assert_eq!(history.get(0).unwrap().sequence, MAX_ENTRIES as u64 + 1);
        assert_eq!(history.get(MAX_ENTRIES - 1).unwrap().value.as_str(), "0001");
    }

    #[test]
    fn duplicate_at_full_capacity_does_not_grow_or_evict() {
        let mut history = SessionHistory::new();
        for index in 0..MAX_ENTRIES {
            history.record(&digits(&format!("{index:04}")));
        }

        assert_eq!(
            history.record(&digits("0000")),
            RecordOutcome::Duplicate { count: 2 }
        );
        assert_eq!(history.len(), MAX_ENTRIES);
        assert_eq!(history.get(0).unwrap().value.as_str(), "0000");
        // Every other entry survived, including the former oldest-but-one.
        assert!(history.contains("0001"));
        assert_eq!(history.get(MAX_ENTRIES - 1).unwrap().value.as_str(), "0001");

        // A value evicted earlier counts as new when recorded again.
        history.record(&digits("9999"));
        assert!(!history.contains("0001"));
        assert_eq!(history.record(&digits("0001")), RecordOutcome::New);
        assert_eq!(history.get(0).unwrap().count, 1);
    }

    #[test]
    fn clear_empties_entries_but_continues_the_sequence() {
        let mut history = SessionHistory::new();
        history.record(&digits("111"));
        history.record(&digits("222"));
        history.clear();

        assert_eq!(history.len(), 0);
        assert!(history.is_empty());
        assert!(history.entries().is_empty());
        assert!(!history.contains("111"));

        // Documented decision: the sequence is never reused, so the first
        // entry after a clear continues where the counter left off.
        assert_eq!(history.record(&digits("333")), RecordOutcome::New);
        assert_eq!(history.get(0).unwrap().sequence, 3);

        // Clearing an already empty history is a no-op for the counter too.
        history.clear();
        history.clear();
        history.record(&digits("444"));
        assert_eq!(history.get(0).unwrap().sequence, 4);
    }
}
