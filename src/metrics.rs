//! Session counters and operational metrics for one work shift.
//!
//! This module only counts. It performs no I/O, reads no clock, and owns
//! no workflow state: the workflow/UI layer observes real outcomes and
//! feeds them in through [`SessionMetrics::record`]. Counters live for the
//! lifetime of a [`SessionMetrics`] value (one application session) and
//! are reset only by an explicit [`SessionMetrics::reset`] call, e.g.
//! when the operator starts a new shift.
//!
//! # Event map: where each event is emitted
//!
//! - [`MetricEvent::Capture`]: once per accepted capture that starts an
//!   OCR job — `Workflow::capture` passing `can_capture`, or
//!   `Workflow::example` — i.e. next to the private `Workflow::recognize`
//!   call that spawns `ocr::Job`. Never per video frame or `tick`.
//! - `Ocr*` events: once per completed OCR job, where `Workflow::tick`
//!   receives `Some(reading)` from `ocr::Job::poll` and calls
//!   `Editor::finish`. The mapping from [`crate::ocr::Reading`] is 1:1
//!   (see [`MetricEvent::from_reading`] / [`SessionMetrics::record_reading`]).
//!   A job discarded by `Workflow::edit` or `Workflow::stop` never
//!   publishes a reading and therefore emits no `Ocr*` event.
//! - [`MetricEvent::ManualEdit`]: only for operator-initiated text
//!   changes flowing through `Workflow::edit` (the UI text-entry
//!   callback). `Editor::finish` also rewrites the text internally, but
//!   that is the OCR suggestion itself and must not be counted.
//! - [`MetricEvent::Generated`]: after `Editor::generate` when the UI
//!   observes `editor.code.is_some()` (validation succeeded and a
//!   barcode exists). Failed validation emits nothing.
//! - [`MetricEvent::DuplicateGenerated`]: additionally to `Generated`,
//!   when recording that generated value in
//!   `crate::history::SessionHistory` returns `RecordOutcome::Duplicate`.
//!   It is a subset of `Generated`, not a separate generation.
//! - [`MetricEvent::Exported`]: after a successful `crate::export::save_*`
//!   call issued by the UI layer.
//! - [`MetricEvent::Dispatched`] / [`MetricEvent::DispatchFailed`]: by
//!   the caller of the dispatch layer (`crate::dispatch`), once per
//!   dispatch attempt, on success or failure respectively.
//!
//! # Rates
//!
//! - `correction_rate = ManualEdit / (OcrAgreed + OcrUncertain)`. Only
//!   `Agreed` and `Uncertain` readings produce a suggestion text in
//!   `Editor::finish` (every other reading leaves the text empty), so
//!   they are the only denominator that an edit can "correct". This
//!   rate can exceed 1.0: a text-entry callback can fire several times
//!   for one corrected value, and the counter faithfully records every
//!   emitted edit event.
//! - `conflict_rate = OcrConflict / total_ocr`, where `total_ocr` is the
//!   sum of all seven `Ocr*` counters (every completed OCR job).
//! - `success_rate = Generated / Capture`: barcodes generated per
//!   capture. It can exceed 1.0 when the operator also generates codes
//!   from purely manual entry without a capture.
//!
//! Every rate returns `None` when its denominator is zero, and `Some`
//! otherwise; rates therefore never return NaN or infinity.

use crate::ocr::Reading;
use std::fmt;

/// One countable outcome observed by the workflow/UI layer.
///
/// The declaration order is stable API: it defines the column order of
/// [`SessionMetrics::to_csv`] and the row order of
/// [`SessionMetrics::summary_lines`]. Append new variants at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum MetricEvent {
    /// An accepted capture started an OCR job.
    Capture = 0,
    /// OCR completed with `Reading::Agreed` (both engines agree).
    OcrAgreed,
    /// OCR completed with `Reading::Uncertain` (single-engine value).
    OcrUncertain,
    /// OCR completed with `Reading::Conflict` (engines disagree).
    OcrConflict,
    /// OCR completed with `Reading::Ambiguous` (e.g. extra words).
    OcrAmbiguous,
    /// OCR completed with `Reading::Empty` (nothing recognizable).
    OcrEmpty,
    /// OCR completed with `Reading::Unavailable` (no engine installed).
    OcrUnavailable,
    /// OCR completed with `Reading::Failed` (engine/timeout failure).
    OcrFailed,
    /// The operator edited the number text (`Workflow::edit` only).
    ManualEdit,
    /// A barcode was generated from valid text.
    Generated,
    /// A generated value was already in the session history.
    DuplicateGenerated,
    /// A barcode image was written to disk successfully.
    Exported,
    /// A dispatch attempt succeeded.
    Dispatched,
    /// A dispatch attempt failed.
    DispatchFailed,
}

impl MetricEvent {
    /// Every event, in declaration (CSV column) order.
    pub const ALL: [Self; 14] = [
        Self::Capture,
        Self::OcrAgreed,
        Self::OcrUncertain,
        Self::OcrConflict,
        Self::OcrAmbiguous,
        Self::OcrEmpty,
        Self::OcrUnavailable,
        Self::OcrFailed,
        Self::ManualEdit,
        Self::Generated,
        Self::DuplicateGenerated,
        Self::Exported,
        Self::Dispatched,
        Self::DispatchFailed,
    ];

    /// Stable machine key for this event.
    ///
    /// These `snake_case` keys are the CSV column names and the keys
    /// returned by [`SessionMetrics::summary_lines`]. They are not
    /// display text: localization maps each key to a label.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::OcrAgreed => "ocr_agreed",
            Self::OcrUncertain => "ocr_uncertain",
            Self::OcrConflict => "ocr_conflict",
            Self::OcrAmbiguous => "ocr_ambiguous",
            Self::OcrEmpty => "ocr_empty",
            Self::OcrUnavailable => "ocr_unavailable",
            Self::OcrFailed => "ocr_failed",
            Self::ManualEdit => "manual_edit",
            Self::Generated => "generated",
            Self::DuplicateGenerated => "duplicate_generated",
            Self::Exported => "exported",
            Self::Dispatched => "dispatched",
            Self::DispatchFailed => "dispatch_failed",
        }
    }

    /// The `Ocr*` event for a completed OCR job.
    ///
    /// The mapping is total and 1:1: every [`Reading`] variant produced
    /// by `ocr::Job::poll` maps to exactly one event, so a completed job
    /// is always counted exactly once.
    pub fn from_reading(reading: &Reading) -> Self {
        match reading {
            Reading::Agreed(_) => Self::OcrAgreed,
            Reading::Uncertain(_) => Self::OcrUncertain,
            Reading::Conflict(_, _) => Self::OcrConflict,
            Reading::Ambiguous | Reading::Clipped => Self::OcrAmbiguous,
            Reading::Empty => Self::OcrEmpty,
            Reading::Unavailable => Self::OcrUnavailable,
            Reading::Failed => Self::OcrFailed,
        }
    }
}

/// Number of counters, one per [`MetricEvent`] variant.
const COUNT: usize = MetricEvent::ALL.len();

/// Saturating `u64` counters for one session/shift.
///
/// Invariants: counters only ever increase through `record` (with
/// `saturating_add`, so they pin at `u64::MAX` instead of wrapping);
/// the only way back to zero is [`reset`](Self::reset).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMetrics {
    counts: [u64; COUNT],
}

impl Default for SessionMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionMetrics {
    /// Creates metrics with every counter at zero.
    pub fn new() -> Self {
        Self { counts: [0; COUNT] }
    }

    /// Test-only constructor with preset counters (in `MetricEvent::ALL`
    /// order), so saturation can be exercised without recording
    /// `u64::MAX` events.
    #[cfg(test)]
    fn with_counts(counts: [u64; COUNT]) -> Self {
        Self { counts }
    }

    /// Records one occurrence of `event`, saturating at `u64::MAX`.
    pub fn record(&mut self, event: MetricEvent) {
        let slot = &mut self.counts[event as usize];
        *slot = slot.saturating_add(1);
    }

    /// Records the `Ocr*` event for one completed OCR job.
    pub fn record_reading(&mut self, reading: &Reading) {
        self.record(MetricEvent::from_reading(reading));
    }

    /// Current count for `event`.
    pub fn get(&self, event: MetricEvent) -> u64 {
        self.counts[event as usize]
    }

    /// Sets every counter back to zero (start of a new shift).
    pub fn reset(&mut self) {
        self.counts = [0; COUNT];
    }

    /// Total accepted captures (`MetricEvent::Capture`).
    pub fn total_captures(&self) -> u64 {
        self.get(MetricEvent::Capture)
    }

    /// Total barcodes generated (`MetricEvent::Generated`), duplicates
    /// included.
    pub fn total_generated(&self) -> u64 {
        self.get(MetricEvent::Generated)
    }

    /// Total completed OCR jobs: the saturating sum of all seven `Ocr*`
    /// counters.
    pub fn total_ocr(&self) -> u64 {
        [
            MetricEvent::OcrAgreed,
            MetricEvent::OcrUncertain,
            MetricEvent::OcrConflict,
            MetricEvent::OcrAmbiguous,
            MetricEvent::OcrEmpty,
            MetricEvent::OcrUnavailable,
            MetricEvent::OcrFailed,
        ]
        .iter()
        .fold(0_u64, |sum, &event| sum.saturating_add(self.get(event)))
    }

    /// Manual edits per OCR suggestion:
    /// `ManualEdit / (OcrAgreed + OcrUncertain)`.
    ///
    /// Only `Agreed`/`Uncertain` readings fill the editor text, so only
    /// they can be corrected. `None` when no suggestion was produced.
    /// Can exceed 1.0 when one value is edited several times.
    pub fn correction_rate(&self) -> Option<f32> {
        let denominator = self
            .get(MetricEvent::OcrAgreed)
            .saturating_add(self.get(MetricEvent::OcrUncertain));
        rate(self.get(MetricEvent::ManualEdit), denominator)
    }

    /// Conflicting readings per completed OCR job:
    /// `OcrConflict / total_ocr`. `None` when no OCR job completed.
    pub fn conflict_rate(&self) -> Option<f32> {
        rate(self.get(MetricEvent::OcrConflict), self.total_ocr())
    }

    /// Barcodes generated per capture: `Generated / Capture`.
    ///
    /// `None` when nothing was captured. Can exceed 1.0 when codes are
    /// also generated from manual entry without a capture.
    pub fn success_rate(&self) -> Option<f32> {
        rate(self.total_generated(), self.total_captures())
    }

    /// One `(key, count)` pair per event, in `MetricEvent::ALL` order.
    ///
    /// Keys are the stable [`MetricEvent::name`] values. This is data
    /// for the UI header: the caller picks the entries it shows and
    /// localizes the labels; this module never builds display text.
    pub fn summary_lines(&self) -> Vec<(&'static str, u64)> {
        MetricEvent::ALL
            .iter()
            .map(|&event| (event.name(), self.get(event)))
            .collect()
    }

    /// Snapshot as CSV: one header row plus one data row.
    ///
    /// Columns are the [`MetricEvent::name`] keys in `MetricEvent::ALL`
    /// order, comma-separated with no quoting (keys and decimal counts
    /// never contain separators). Both rows end with `\n`. The column
    /// order is stable: future events are appended at the end.
    pub fn to_csv(&self) -> String {
        let mut out = String::new();
        for (index, event) in MetricEvent::ALL.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(event.name());
        }
        out.push('\n');
        for (index, &event) in MetricEvent::ALL.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(&self.get(event).to_string());
        }
        out.push('\n');
        out
    }
}

/// `numerator / denominator` as `f32`, or `None` for a zero denominator.
///
/// The division is done in `f64`; with `u64` inputs the quotient is at
/// most `u64::MAX`, far inside `f32` range, so the result is always
/// finite — never NaN or infinity.
fn rate(numerator: u64, denominator: u64) -> Option<f32> {
    if denominator == 0 {
        return None;
    }
    Some((numerator as f64 / denominator as f64) as f32)
}

/// Debug-oriented compact form, e.g. `capture=4 ocr_agreed=2 …`.
///
/// This is diagnostic output only, never localized UI text and not a
/// parsing format; use [`SessionMetrics::to_csv`] for stable output.
impl fmt::Display for SessionMetrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (key, count)) in self.summary_lines().iter().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{key}={count}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::number::Digits;

    const HEADER: &str = "capture,ocr_agreed,ocr_uncertain,ocr_conflict,ocr_ambiguous,\
ocr_empty,ocr_unavailable,ocr_failed,manual_edit,generated,\
duplicate_generated,exported,dispatched,dispatch_failed";

    fn digits(text: &str) -> Digits {
        Digits::parse(text).unwrap()
    }

    fn record_many(metrics: &mut SessionMetrics, event: MetricEvent, times: u64) {
        for _ in 0..times {
            metrics.record(event);
        }
    }

    /// A small realistic shift: 4 captures, 2 agreed + 2 uncertain
    /// readings, 2 manual corrections, 2 generations (one duplicate),
    /// 1 export and 1 successful dispatch. Every rate is an exact
    /// binary fraction, so `assert_eq` on `f32` is sound.
    fn shift() -> SessionMetrics {
        let mut metrics = SessionMetrics::new();
        record_many(&mut metrics, MetricEvent::Capture, 4);
        record_many(&mut metrics, MetricEvent::OcrAgreed, 2);
        record_many(&mut metrics, MetricEvent::OcrUncertain, 2);
        record_many(&mut metrics, MetricEvent::ManualEdit, 2);
        record_many(&mut metrics, MetricEvent::Generated, 2);
        metrics.record(MetricEvent::DuplicateGenerated);
        metrics.record(MetricEvent::Exported);
        metrics.record(MetricEvent::Dispatched);
        metrics
    }

    #[test]
    fn realistic_shift_counts_and_exact_rates() {
        let metrics = shift();
        assert_eq!(metrics.total_captures(), 4);
        assert_eq!(metrics.total_generated(), 2);
        assert_eq!(metrics.total_ocr(), 4);
        assert_eq!(metrics.get(MetricEvent::OcrAgreed), 2);
        assert_eq!(metrics.get(MetricEvent::OcrUncertain), 2);
        assert_eq!(metrics.get(MetricEvent::ManualEdit), 2);
        assert_eq!(metrics.get(MetricEvent::DuplicateGenerated), 1);
        assert_eq!(metrics.get(MetricEvent::Exported), 1);
        assert_eq!(metrics.get(MetricEvent::Dispatched), 1);
        assert_eq!(metrics.get(MetricEvent::DispatchFailed), 0);
        // correction = 2 edits / (2 agreed + 2 uncertain) = 1/2.
        assert_eq!(metrics.correction_rate(), Some(0.5));
        // conflict = 0 / 4 completed OCR jobs.
        assert_eq!(metrics.conflict_rate(), Some(0.0));
        // success = 2 generated / 4 captures = 1/2.
        assert_eq!(metrics.success_rate(), Some(0.5));
        assert_eq!(
            metrics.to_csv(),
            format!("{HEADER}\n4,2,2,0,0,0,0,0,2,2,1,1,1,0\n")
        );
    }

    #[test]
    fn conflict_rate_uses_all_completed_ocr_jobs() {
        let mut metrics = SessionMetrics::new();
        metrics.record(MetricEvent::OcrAgreed);
        metrics.record(MetricEvent::OcrUncertain);
        metrics.record(MetricEvent::OcrConflict);
        metrics.record(MetricEvent::OcrEmpty);
        assert_eq!(metrics.total_ocr(), 4);
        // 1 conflict / 4 completed jobs = 1/4, exactly representable.
        assert_eq!(metrics.conflict_rate(), Some(0.25));
        // No manual edits, but suggestions exist: rate is 0, not None.
        assert_eq!(metrics.correction_rate(), Some(0.0));
    }

    #[test]
    fn zero_events_give_none_rates_and_zero_csv() {
        let metrics = SessionMetrics::new();
        assert_eq!(metrics.correction_rate(), None);
        assert_eq!(metrics.conflict_rate(), None);
        assert_eq!(metrics.success_rate(), None);
        assert_eq!(metrics.total_captures(), 0);
        assert_eq!(metrics.total_generated(), 0);
        assert_eq!(metrics.total_ocr(), 0);
        assert_eq!(
            metrics.to_csv(),
            format!("{HEADER}\n0,0,0,0,0,0,0,0,0,0,0,0,0,0\n")
        );
        assert!(metrics.summary_lines().iter().all(|&(_, n)| n == 0));
    }

    #[test]
    fn rates_are_none_only_when_their_denominator_is_zero() {
        let mut metrics = SessionMetrics::new();
        // Edits and generations without any OCR suggestion or capture:
        // every denominator is still zero, so still None (never NaN).
        metrics.record(MetricEvent::ManualEdit);
        metrics.record(MetricEvent::Generated);
        metrics.record(MetricEvent::OcrConflict);
        assert_eq!(metrics.correction_rate(), None);
        assert_eq!(metrics.success_rate(), None);
        // One completed job, and it conflicted: 1/1.
        assert_eq!(metrics.conflict_rate(), Some(1.0));
        // Now a suggestion and a capture arrive: 1/1 and 1/1.
        metrics.record(MetricEvent::OcrAgreed);
        metrics.record(MetricEvent::Capture);
        assert_eq!(metrics.correction_rate(), Some(1.0));
        assert_eq!(metrics.success_rate(), Some(1.0));
        // Conflict denominator grew to 2 jobs: 1/2.
        assert_eq!(metrics.conflict_rate(), Some(0.5));
    }

    #[test]
    fn correction_and_success_rates_can_exceed_one() {
        let mut metrics = SessionMetrics::new();
        metrics.record(MetricEvent::Capture);
        metrics.record(MetricEvent::OcrUncertain);
        record_many(&mut metrics, MetricEvent::ManualEdit, 2);
        record_many(&mut metrics, MetricEvent::Generated, 2);
        // Two edits against one suggestion; two codes (one from manual
        // entry) against one capture. Documented, not clamped.
        assert_eq!(metrics.correction_rate(), Some(2.0));
        assert_eq!(metrics.success_rate(), Some(2.0));
    }

    #[test]
    fn every_reading_maps_to_exactly_one_ocr_event() {
        let readings = [
            (Reading::Agreed(digits("007")), MetricEvent::OcrAgreed),
            (Reading::Uncertain(digits("007")), MetricEvent::OcrUncertain),
            (
                Reading::Conflict(digits("007"), digits("001")),
                MetricEvent::OcrConflict,
            ),
            (Reading::Ambiguous, MetricEvent::OcrAmbiguous),
            (Reading::Empty, MetricEvent::OcrEmpty),
            (Reading::Unavailable, MetricEvent::OcrUnavailable),
            (Reading::Failed, MetricEvent::OcrFailed),
        ];
        let mut metrics = SessionMetrics::new();
        for (reading, event) in &readings {
            assert_eq!(MetricEvent::from_reading(reading), *event);
            metrics.record_reading(reading);
            assert_eq!(metrics.get(*event), 1);
        }
        assert_eq!(metrics.total_ocr(), 7);
    }

    #[test]
    fn summary_lines_are_stable_keys_in_event_order() {
        let lines = shift().summary_lines();
        assert_eq!(lines.len(), MetricEvent::ALL.len());
        let keys: Vec<&str> = lines.iter().map(|&(key, _)| key).collect();
        assert_eq!(keys.join(","), HEADER);
        assert_eq!(lines[0], ("capture", 4));
        assert_eq!(lines[13], ("dispatch_failed", 0));
        for (&(key, count), &event) in lines.iter().zip(&MetricEvent::ALL) {
            assert_eq!(key, event.name());
            assert_eq!(count, shift().get(event));
        }
        // Keys must stay CSV-safe single tokens.
        for &(key, _) in &lines {
            assert!(!key.contains([',', '"', '\n', '\r', ' ']));
            assert!(key.is_ascii());
        }
    }

    #[test]
    fn reset_returns_to_the_zero_state() {
        let mut metrics = shift();
        metrics.reset();
        assert_eq!(metrics, SessionMetrics::new());
        assert_eq!(metrics.correction_rate(), None);
        assert_eq!(metrics.conflict_rate(), None);
        assert_eq!(metrics.success_rate(), None);
        // Recording after a reset starts again from zero.
        metrics.record(MetricEvent::Capture);
        assert_eq!(metrics.total_captures(), 1);
    }

    #[test]
    fn counters_saturate_at_u64_max() {
        // Real saturation needs u64::MAX records; preset the counters
        // through the test-only constructor instead.
        let mut counts = [0_u64; COUNT];
        counts[MetricEvent::Capture as usize] = u64::MAX;
        counts[MetricEvent::OcrAgreed as usize] = u64::MAX;
        counts[MetricEvent::OcrUncertain as usize] = u64::MAX;
        let mut metrics = SessionMetrics::with_counts(counts);
        metrics.record(MetricEvent::Capture);
        assert_eq!(metrics.total_captures(), u64::MAX);
        // Saturating sums: denominators pin at MAX, rates stay finite.
        assert_eq!(metrics.total_ocr(), u64::MAX);
        assert_eq!(metrics.correction_rate(), Some(0.0));
        assert_eq!(metrics.conflict_rate(), Some(0.0));
        assert_eq!(metrics.success_rate(), Some(0.0));
        for value in [
            metrics.correction_rate().unwrap(),
            metrics.conflict_rate().unwrap(),
            metrics.success_rate().unwrap(),
        ] {
            assert!(value.is_finite());
        }
    }

    #[test]
    fn display_is_the_compact_debug_form() {
        assert_eq!(
            shift().to_string(),
            "capture=4 ocr_agreed=2 ocr_uncertain=2 ocr_conflict=0 \
             ocr_ambiguous=0 ocr_empty=0 ocr_unavailable=0 ocr_failed=0 \
             manual_edit=2 generated=2 duplicate_generated=1 exported=1 \
             dispatched=1 dispatch_failed=0"
        );
    }
}
