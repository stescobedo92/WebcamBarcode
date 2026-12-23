//! Continuous auto-capture decision logic: a pure, deterministic state
//! machine that decides *when* a live frame is worth capturing on its
//! own, without a button press.
//!
//! There is no camera, no clock, and no I/O here. Time enters only as a
//! count of [`ContinuousController::observe`] calls — one call per
//! workflow tick — so the same observation sequence always yields the
//! same decisions. The caller (workflow/UI) gathers one [`Observation`]
//! per tick from the pieces it already owns and acts on the returned
//! [`AutoAction`].
//!
//! This automates **Capture only, never Generate**: `CaptureNow` means
//! "run the existing manual capture path on the current frame". The
//! recognized digits still land in the editor for human review; nothing
//! here confirms, generates, or dispatches a barcode.
//!
//! # State diagram
//!
//! ```text
//!                set_enabled(true)
//!  ┌───────┐  ─────────────────────▶  ┌────────────┐
//!  │  Off  │                          │  Watching  │
//!  │       │  ◀─────────────────────  │  streak <  │
//!  └───────┘     set_enabled(false)   │  required  │
//!      ▲            (resets all)      └────────────┘
//!      │                                   │
//!      │      streak reaches required      │ any ineligible frame
//!      │      (returns CaptureNow)         │ resets streak to 0
//!      │                                   ▼ (stays Watching)
//!      │                            ┌────────────┐
//!      └───── set_enabled(false) ── │  Cooldown  │
//!                                   └────────────┘
//!                                          │
//!        rearm needs BOTH: cooldown_frames fresh frames elapsed
//!        AND a fresh scene-change frame (unstable or non-Ready)
//!                                          ▼
//!                                     Watching (streak 0)
//! ```
//!
//! `set_enabled(false)` from any state resets everything and lands in
//! `Off`. [`ContinuousController::reset`] clears streak/cooldown but
//! keeps the enabled flag (e.g. on camera reopen).
//!
//! # Eligibility and streak breaking
//!
//! A frame counts toward the ready streak only when *all* of these
//! hold: continuous mode is enabled, the frame is fresh, the scene is
//! stable, the quality verdict is `Ready`, no OCR job is running, and
//! the editor holds no unreviewed code. **Any** observation that fails
//! one of these — non-fresh, unstable, non-`Ready` (including `None`),
//! `ocr_busy`, or `editor_has_unreviewed_code` — resets the streak to
//! zero instead of merely pausing it. Breaking (not pausing) on
//! `ocr_busy` is a deliberate, fixed decision: a preserved streak could
//! fire late, the moment OCR finishes, on a sheet the user has already
//! swapped or is still positioning. Requiring a full fresh streak
//! costs ~300 ms and guarantees the fired frame was seen, stable, and
//! ready *continuously* up to the capture instant. The same reasoning
//! applies to the editor gate.
//!
//! # Cooldown and rearming
//!
//! Returning `CaptureNow` enters `Cooldown` immediately, so the same
//! still sheet can never refire. Rearming requires both conditions:
//!
//! 1. at least `cooldown_frames` **fresh** frames have been observed
//!    since the capture (non-fresh ticks do not advance the counter —
//!    the unit is frames, not ticks), and
//! 2. at least one fresh frame showed a scene change: unstable, or a
//!    verdict other than `Some(Ready)` (`None` included). This proves
//!    the captured sheet left or moved.
//!
//! The observation that completes rearming is consumed by the
//! cooldown: the streak starts counting on the *next* observation.
//! With `cooldown_frames == 0` condition 1 is already met, but the
//! scene-change gate (2) still applies in full.

use crate::quality::QualityVerdict;

/// Default sustained-ready streak: 10 frames is roughly 320 ms at the
/// ~31 fps a typical webcam delivers. UNCALIBRATED against a real
/// camera; treat it as a starting point, not a tuned value.
pub const DEFAULT_REQUIRED_READY_FRAMES: usize = 10;

/// Default minimum fresh frames between an auto-capture and rearming:
/// 30 frames is roughly 1 s at ~31 fps, enough to swap a sheet without
/// feeling sluggish. UNCALIBRATED, like
/// [`DEFAULT_REQUIRED_READY_FRAMES`].
pub const DEFAULT_COOLDOWN_FRAMES: usize = 30;

/// Tuning for [`ContinuousController`]. Counts are in observed frames,
/// never wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinuousConfig {
    /// Consecutive eligible frames required before firing. Clamped to
    /// at least 1 by [`ContinuousConfig::new`] and again by
    /// [`ContinuousController::new`], so a struct literal with `0`
    /// behaves as `1` rather than firing without any ready frame.
    pub required_ready_frames: usize,
    /// Minimum fresh frames between a capture and rearming (the
    /// scene-change gate applies on top of this; see module docs).
    /// `0` is allowed and means "scene change only".
    pub cooldown_frames: usize,
}

impl ContinuousConfig {
    /// Build a config with `required_ready_frames` clamped to >= 1.
    pub fn new(required_ready_frames: usize, cooldown_frames: usize) -> Self {
        Self {
            required_ready_frames,
            cooldown_frames,
        }
        .sanitized()
    }

    /// This config with `required_ready_frames` clamped to >= 1.
    pub fn sanitized(self) -> Self {
        Self {
            required_ready_frames: self.required_ready_frames.max(1),
            cooldown_frames: self.cooldown_frames,
        }
    }
}

impl Default for ContinuousConfig {
    /// 10 sustained-ready frames (~320 ms at ~31 fps) and a 30-frame
    /// (~1 s) minimum cooldown. See the constants for rationale.
    fn default() -> Self {
        Self {
            required_ready_frames: DEFAULT_REQUIRED_READY_FRAMES,
            cooldown_frames: DEFAULT_COOLDOWN_FRAMES,
        }
    }
}

/// One tick of facts about the live pipeline, gathered by the caller.
///
/// Field mapping to the existing workflow, for the integrator:
/// - `fresh_frame`: `Workflow::can_capture()` (live camera, camera
///   fresh, a frame is stored).
/// - `scene_stable`: `StabilityTracker::is_stable()` after feeding it
///   the stored frame.
/// - `verdict`: `quality::analyze(..).map(|q| q.verdict)` on the
///   stored frame; `None` when analysis is unavailable/rejected.
/// - `ocr_busy`: `Workflow::reading()`.
/// - `editor_has_unreviewed_code`: decided by the caller — e.g. the
///   editor holds an OCR suggestion or generated barcode the human has
///   not confirmed yet (`editor.reading.is_some() ||
///   editor.code.is_some()`). The controller stays conservative: while
///   this is `true` it never fires, so an auto-capture can never
///   clobber work awaiting review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    /// A new, usable live frame backs this observation.
    pub fresh_frame: bool,
    /// The scene has been stable long enough (`StabilityTracker`).
    pub scene_stable: bool,
    /// Quality verdict for the frame, if one was computed.
    pub verdict: Option<QualityVerdict>,
    /// An OCR/recognition job is currently running.
    pub ocr_busy: bool,
    /// The editor holds a suggestion/code the human has not reviewed.
    pub editor_has_unreviewed_code: bool,
}

/// Controller state, for UI display. Pair with
/// [`ContinuousController::ready_streak`] /
/// [`ContinuousController::required_ready_frames`] for progress in
/// `Watching`, and [`ContinuousController::cooldown_remaining`] in
/// `Cooldown` (which can outlast the counter while it waits for a
/// scene change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoState {
    /// Continuous mode is disabled; `observe` always returns `None`.
    Off,
    /// Enabled and counting consecutive eligible frames.
    Watching,
    /// Just captured; waiting out the cooldown and a scene change
    /// before it may fire again.
    Cooldown,
}

/// What the caller should do after an `observe` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAction {
    /// Do nothing this tick.
    None,
    /// Run the normal capture path on the current frame now. This is
    /// the *only* firing signal, and it is returned exactly once per
    /// streak — on the frame that completes it.
    CaptureNow,
}

/// The continuous-capture decision machine. Starts disabled (`Off`);
/// the caller opts in with [`ContinuousController::set_enabled`],
/// mirroring the persisted `auto_continuous` setting (default off).
#[derive(Debug, Clone)]
pub struct ContinuousController {
    config: ContinuousConfig,
    enabled: bool,
    ready_streak: usize,
    /// In cooldown (post-capture, not yet rearmed).
    cooling: bool,
    cooldown_remaining: usize,
    /// A fresh unstable or non-`Ready` frame was seen since capture.
    scene_change_seen: bool,
}

impl ContinuousController {
    /// New controller, disabled, with `config` sanitized
    /// (`required_ready_frames` clamped to at least 1).
    pub fn new(config: ContinuousConfig) -> Self {
        Self {
            config: config.sanitized(),
            enabled: false,
            ready_streak: 0,
            cooling: false,
            cooldown_remaining: 0,
            scene_change_seen: false,
        }
    }

    /// The sanitized configuration in effect.
    pub fn config(&self) -> ContinuousConfig {
        self.config
    }

    /// Whether continuous mode is currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Current state for UI display.
    pub fn state(&self) -> AutoState {
        if !self.enabled {
            AutoState::Off
        } else if self.cooling {
            AutoState::Cooldown
        } else {
            AutoState::Watching
        }
    }

    /// Current consecutive-eligible-frame streak (0 in `Off` and
    /// `Cooldown`). UI progress: `ready_streak() /
    /// required_ready_frames()`.
    pub fn ready_streak(&self) -> usize {
        self.ready_streak
    }

    /// Streak length that triggers `CaptureNow` (already clamped).
    pub fn required_ready_frames(&self) -> usize {
        self.config.required_ready_frames
    }

    /// Fresh frames still to wait out in `Cooldown`. Rearming also
    /// needs a scene change, so `Cooldown` may persist at 0.
    pub fn cooldown_remaining(&self) -> usize {
        self.cooldown_remaining
    }

    /// Enable or disable continuous mode. Disabling resets everything
    /// (streak, cooldown, scene-change evidence) and lands in `Off`,
    /// so toggling the mode off mid-streak can never fire later from
    /// the preserved progress. Re-enabling starts clean in `Watching`.
    /// Calling with the current value is a no-op (progress is kept).
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.reset();
    }

    /// Clear streak, cooldown, and scene-change evidence while keeping
    /// the enabled flag. If enabled, the controller returns to
    /// `Watching` with a zero streak. Because this deliberately
    /// bypasses the scene-change rearm gate, reserve it for moments
    /// the caller knows the pipeline restarted (camera reopened,
    /// session stopped) — never as a per-tick call.
    pub fn reset(&mut self) {
        self.ready_streak = 0;
        self.cooling = false;
        self.cooldown_remaining = 0;
        self.scene_change_seen = false;
    }

    /// Tell the controller a capture happened outside `CaptureNow`
    /// (e.g. the user pressed Capture manually while continuous mode
    /// is on), so it applies the same cooldown + scene-change gate and
    /// cannot auto-fire on the sheet that was just shot. Not needed
    /// after `CaptureNow` — `observe` already entered cooldown when
    /// it returned it — and a no-op while disabled. Call it at the
    /// capture instant; it restarts the full cooldown.
    pub fn notify_captured(&mut self) {
        if self.enabled {
            self.enter_cooldown();
        }
    }

    /// Feed one tick of observations and get the decision for it.
    ///
    /// Fires `CaptureNow` only from `Watching`, on the exact frame
    /// where the eligible streak reaches `required_ready_frames`; see
    /// the module docs for what "eligible" means and how the
    /// post-capture cooldown rearms.
    pub fn observe(&mut self, observation: &Observation) -> AutoAction {
        if !self.enabled {
            return AutoAction::None;
        }

        if self.cooling {
            self.observe_cooldown(observation);
            return AutoAction::None;
        }

        if Self::is_eligible(observation) {
            self.ready_streak = self.ready_streak.saturating_add(1);
            if self.ready_streak >= self.config.required_ready_frames {
                self.enter_cooldown();
                return AutoAction::CaptureNow;
            }
        } else {
            self.ready_streak = 0;
        }
        AutoAction::None
    }

    /// Every gate for counting a frame toward the firing streak. Any
    /// failure resets the streak (see module docs for the `ocr_busy`
    /// and editor-gate rationale).
    fn is_eligible(observation: &Observation) -> bool {
        observation.fresh_frame
            && observation.scene_stable
            && observation.verdict == Some(QualityVerdict::Ready)
            && !observation.ocr_busy
            && !observation.editor_has_unreviewed_code
    }

    /// One cooldown tick. Only fresh frames advance time here: they
    /// count down the remaining frames and may supply the
    /// scene-change evidence (unstable, or a verdict other than
    /// `Some(Ready)`). The completing observation is consumed — when
    /// both gates pass the controller rearms to `Watching` with a zero
    /// streak and this tick still returns `None` to the caller.
    fn observe_cooldown(&mut self, observation: &Observation) {
        if !observation.fresh_frame {
            return;
        }
        if !observation.scene_stable || observation.verdict != Some(QualityVerdict::Ready) {
            self.scene_change_seen = true;
        }
        self.cooldown_remaining = self.cooldown_remaining.saturating_sub(1);
        if self.cooldown_remaining == 0 && self.scene_change_seen {
            self.cooling = false;
            self.scene_change_seen = false;
            self.ready_streak = 0;
        }
    }

    fn enter_cooldown(&mut self) {
        self.ready_streak = 0;
        self.cooling = true;
        self.cooldown_remaining = self.config.cooldown_frames;
        self.scene_change_seen = false;
    }
}

impl Default for ContinuousController {
    /// Disabled controller with [`ContinuousConfig::default`].
    fn default() -> Self {
        Self::new(ContinuousConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fully eligible frame: fresh, stable, `Ready`, idle OCR,
    /// clean editor. Tests mutate one field at a time from here.
    fn ready() -> Observation {
        Observation {
            fresh_frame: true,
            scene_stable: true,
            verdict: Some(QualityVerdict::Ready),
            ocr_busy: false,
            editor_has_unreviewed_code: false,
        }
    }

    fn controller(required: usize, cooldown: usize) -> ContinuousController {
        let mut controller = ContinuousController::new(ContinuousConfig::new(required, cooldown));
        controller.set_enabled(true);
        controller
    }

    /// Feed `observation` `times` times, asserting `None` every time.
    fn feed_none(controller: &mut ContinuousController, observation: &Observation, times: usize) {
        for _ in 0..times {
            assert_eq!(controller.observe(observation), AutoAction::None);
        }
    }

    /// Drive a Watching controller to a capture with eligible frames.
    fn fire(controller: &mut ContinuousController) {
        let required = controller.required_ready_frames();
        feed_none(controller, &ready(), required - 1);
        assert_eq!(controller.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn fires_exactly_on_frame_n_not_n_minus_1() {
        let mut c = controller(3, 2);
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.observe(&ready()), AutoAction::None);
        assert_eq!(c.ready_streak(), 1);
        assert_eq!(c.observe(&ready()), AutoAction::None);
        assert_eq!(c.ready_streak(), 2); // N - 1: still no fire
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        // Firing consumes the streak and enters cooldown at once.
        assert_eq!(c.ready_streak(), 0);
        assert_eq!(c.state(), AutoState::Cooldown);
        assert_eq!(c.cooldown_remaining(), 2);
    }

    #[test]
    fn never_refires_on_the_same_still_sheet_without_scene_change() {
        let mut c = controller(3, 2);
        fire(&mut c);
        // Far more eligible frames than cooldown + required: the
        // counter runs out, but with no scene change the controller
        // stays in Cooldown and never accumulates a streak.
        feed_none(&mut c, &ready(), 20);
        assert_eq!(c.state(), AutoState::Cooldown);
        assert_eq!(c.cooldown_remaining(), 0);
        assert_eq!(c.ready_streak(), 0);
    }

    #[test]
    fn rearms_after_instability_and_requires_a_full_new_streak() {
        let mut c = controller(3, 2);
        fire(&mut c);
        feed_none(&mut c, &ready(), 5); // counter done, still gated
        // One fresh unstable frame is the scene change; it rearms and
        // is itself consumed (streak starts on the next frame).
        let moved = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&moved), AutoAction::None);
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.ready_streak(), 0);
        feed_none(&mut c, &ready(), 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn rearms_after_a_non_ready_verdict_as_scene_change() {
        let mut c = controller(1, 1);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        // A stable but blurry fresh frame is also proof the captured
        // sheet is gone (or at least no longer presentable).
        let blurry = Observation {
            verdict: Some(QualityVerdict::Blurry),
            ..ready()
        };
        assert_eq!(c.observe(&blurry), AutoAction::None);
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn cooldown_minimum_is_enforced_even_with_an_early_scene_change() {
        let mut c = controller(1, 3);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        let moved = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&moved), AutoAction::None); // cooldown 3 -> 2
        assert_eq!(c.state(), AutoState::Cooldown);
        assert_eq!(c.observe(&ready()), AutoAction::None); // 2 -> 1
        // 1 -> 0 with the scene change on record: rearms, but the
        // completing frame is consumed by the cooldown, so a
        // required==1 controller still does not fire on it.
        assert_eq!(c.observe(&ready()), AutoAction::None);
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn zero_cooldown_still_requires_a_scene_change() {
        let mut c = controller(1, 0);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        feed_none(&mut c, &ready(), 5);
        assert_eq!(c.state(), AutoState::Cooldown);
        let moved = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&moved), AutoAction::None);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn non_fresh_frames_do_not_advance_cooldown_or_count_as_scene_change() {
        let mut c = controller(1, 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        // Unstable but not fresh: there is no new frame, so neither
        // the counter nor the scene-change evidence may move.
        let stale_moved = Observation {
            fresh_frame: false,
            scene_stable: false,
            ..ready()
        };
        feed_none(&mut c, &stale_moved, 10);
        assert_eq!(c.state(), AutoState::Cooldown);
        assert_eq!(c.cooldown_remaining(), 2);
        // Two fresh changed frames run the counter out and rearm.
        let moved = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&moved), AutoAction::None);
        assert_eq!(c.cooldown_remaining(), 1);
        assert_eq!(c.observe(&moved), AutoAction::None);
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn never_fires_on_non_ready_verdicts_or_missing_verdict() {
        for verdict in [
            None,
            Some(QualityVerdict::TooDark),
            Some(QualityVerdict::TooBrightOrGlare),
            Some(QualityVerdict::Blurry),
            Some(QualityVerdict::LowContrast),
        ] {
            let mut c = controller(3, 0);
            let observation = Observation { verdict, ..ready() };
            feed_none(&mut c, &observation, 10);
            assert_eq!(c.ready_streak(), 0, "{verdict:?}");
            assert_eq!(c.state(), AutoState::Watching, "{verdict:?}");
        }
    }

    #[test]
    fn any_ineligible_frame_breaks_the_streak() {
        let breakers = [
            Observation {
                fresh_frame: false,
                ..ready()
            },
            Observation {
                scene_stable: false,
                ..ready()
            },
            Observation {
                verdict: Some(QualityVerdict::TooDark),
                ..ready()
            },
            Observation {
                verdict: None,
                ..ready()
            },
        ];
        for breaker in breakers {
            let mut c = controller(3, 0);
            feed_none(&mut c, &ready(), 2);
            assert_eq!(c.ready_streak(), 2, "{breaker:?}");
            assert_eq!(c.observe(&breaker), AutoAction::None);
            assert_eq!(c.ready_streak(), 0, "{breaker:?}");
            // A full streak is needed again, not just one more frame.
            feed_none(&mut c, &ready(), 2);
            assert_eq!(c.observe(&ready()), AutoAction::CaptureNow, "{breaker:?}");
        }
    }

    #[test]
    fn ocr_busy_never_fires_and_breaks_the_streak() {
        let mut c = controller(3, 0);
        feed_none(&mut c, &ready(), 2);
        let busy = Observation {
            ocr_busy: true,
            ..ready()
        };
        // Even a frame that would complete the streak cannot fire
        // while OCR runs, and the preserved progress is discarded so
        // the controller cannot fire late on a swapped sheet.
        feed_none(&mut c, &busy, 5);
        assert_eq!(c.ready_streak(), 0);
        feed_none(&mut c, &ready(), 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn unreviewed_editor_code_never_fires_and_breaks_the_streak() {
        let mut c = controller(3, 0);
        feed_none(&mut c, &ready(), 2);
        let blocked = Observation {
            editor_has_unreviewed_code: true,
            ..ready()
        };
        feed_none(&mut c, &blocked, 5);
        assert_eq!(c.ready_streak(), 0);
        // Once the human has reviewed, a full fresh streak is needed.
        feed_none(&mut c, &ready(), 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn disabling_mid_streak_cancels_it_and_off_never_fires() {
        let mut c = controller(3, 0);
        feed_none(&mut c, &ready(), 2);
        c.set_enabled(false);
        assert_eq!(c.state(), AutoState::Off);
        assert_eq!(c.ready_streak(), 0);
        feed_none(&mut c, &ready(), 5); // Off observes nothing
        c.set_enabled(true);
        assert_eq!(c.state(), AutoState::Watching);
        // The pre-disable progress must not carry over.
        feed_none(&mut c, &ready(), 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn starts_disabled_and_set_enabled_true_is_idempotent() {
        let mut c = ContinuousController::new(ContinuousConfig::new(3, 0));
        assert!(!c.is_enabled());
        assert_eq!(c.state(), AutoState::Off);
        feed_none(&mut c, &ready(), 5);
        c.set_enabled(true);
        feed_none(&mut c, &ready(), 2);
        c.set_enabled(true); // no-op: must not wipe the streak
        assert_eq!(c.ready_streak(), 2);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn required_one_fires_on_the_first_eligible_frame() {
        let mut c = controller(1, 0);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
        // ...but ineligible frames still cannot fire with required==1.
        let mut c = controller(1, 0);
        let unstable = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&unstable), AutoAction::None);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn required_ready_frames_is_clamped_to_at_least_one() {
        assert_eq!(ContinuousConfig::new(0, 5).required_ready_frames, 1);
        // Even a raw struct literal is sanitized by the controller.
        let literal = ContinuousConfig {
            required_ready_frames: 0,
            cooldown_frames: 0,
        };
        let mut c = ContinuousController::new(literal);
        assert_eq!(c.required_ready_frames(), 1);
        assert_eq!(c.config().required_ready_frames, 1);
        c.set_enabled(true);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);
    }

    #[test]
    fn defaults_are_documented_starting_points() {
        let config = ContinuousConfig::default();
        assert_eq!(config.required_ready_frames, DEFAULT_REQUIRED_READY_FRAMES);
        assert_eq!(config.cooldown_frames, DEFAULT_COOLDOWN_FRAMES);
        assert_eq!(DEFAULT_REQUIRED_READY_FRAMES, 10);
        assert_eq!(DEFAULT_COOLDOWN_FRAMES, 30);
        let c = ContinuousController::default();
        assert_eq!(c.config(), config);
        assert_eq!(c.state(), AutoState::Off);
    }

    #[test]
    fn notify_captured_applies_the_same_gate_and_is_noop_when_off() {
        // Manual capture while enabled: same sheet must not refire.
        let mut c = controller(1, 0);
        c.notify_captured();
        assert_eq!(c.state(), AutoState::Cooldown);
        feed_none(&mut c, &ready(), 3);
        let moved = Observation {
            scene_stable: false,
            ..ready()
        };
        assert_eq!(c.observe(&moved), AutoAction::None);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);

        // While off it must not arm anything.
        let mut off = ContinuousController::default();
        off.notify_captured();
        assert_eq!(off.state(), AutoState::Off);
        off.set_enabled(true);
        assert_eq!(off.state(), AutoState::Watching);
    }

    #[test]
    fn reset_clears_progress_and_cooldown_but_keeps_enabled() {
        let mut c = controller(2, 5);
        fire(&mut c);
        assert_eq!(c.state(), AutoState::Cooldown);
        c.reset();
        assert!(c.is_enabled());
        assert_eq!(c.state(), AutoState::Watching);
        assert_eq!(c.cooldown_remaining(), 0);
        // Reset is the caller saying "new session": no scene change
        // is required afterwards (documented behavior).
        assert_eq!(c.observe(&ready()), AutoAction::None);
        assert_eq!(c.observe(&ready()), AutoAction::CaptureNow);

        // Reset while off stays off.
        c.set_enabled(false);
        c.reset();
        assert_eq!(c.state(), AutoState::Off);
    }
}
