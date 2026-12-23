//! Live capture guidance: per-frame quality metrics and frame stability.
//!
//! Everything here is a pure function (or a small explicit state machine)
//! over borrowed grayscale slices — no camera, UI, or allocation of
//! frame-sized buffers. `analyze` makes two linear passes over the pixels
//! and keeps only a fixed 256-bin histogram; [`StabilityTracker`] stores
//! only a downsampled grid of at most 32x18 cells.
//!
//! Thresholds are **uncalibrated**: they were picked from common
//! rule-of-thumb values (notably the Laplacian-variance blur cutoff) and
//! have NOT been tuned against a real webcam, real labels, or real
//! lighting. Treat every verdict as a hint until they are calibrated.

/// A pixel at or above this value counts as clipped/glare for
/// [`FrameQuality::glare_fraction`].
pub const GLARE_PIXEL_MIN: u8 = 250;
/// UNCALIBRATED: mean luma strictly below this is [`QualityVerdict::TooDark`].
pub const DARK_MEAN_MAX: f32 = 35.0;
/// UNCALIBRATED: mean luma strictly above this is
/// [`QualityVerdict::TooBrightOrGlare`] even without clipped pixels.
pub const BRIGHT_MEAN_MIN: f32 = 235.0;
/// UNCALIBRATED: glare fraction strictly above this is
/// [`QualityVerdict::TooBrightOrGlare`]. White label stock under strong
/// light can legitimately clip, so this is the threshold most in need of
/// real-camera calibration.
pub const GLARE_FRACTION_MAX: f32 = 0.15;
/// UNCALIBRATED: contrast (p95 - p5 of luma) strictly below this is
/// [`QualityVerdict::LowContrast`].
pub const MIN_CONTRAST: f32 = 40.0;
/// UNCALIBRATED: Laplacian variance strictly below this is
/// [`QualityVerdict::Blurry`]. 100 is the widely used rule-of-thumb
/// cutoff, but its scale depends on resolution and scene texture.
pub const MIN_SHARPNESS: f32 = 100.0;

/// Maximum downsampled grid width kept by [`StabilityTracker`].
pub const GRID_MAX_WIDTH: usize = 32;
/// Maximum downsampled grid height kept by [`StabilityTracker`].
pub const GRID_MAX_HEIGHT: usize = 18;

/// One-word assessment of a frame, ordered by the checks in [`analyze`]:
/// darkness first, then brightness/glare, then contrast, then blur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityVerdict {
    /// All metrics pass; the frame is a good capture candidate.
    Ready,
    /// Mean luma below [`DARK_MEAN_MAX`].
    TooDark,
    /// Mean luma above [`BRIGHT_MEAN_MIN`] or too many clipped pixels.
    TooBrightOrGlare,
    /// Laplacian variance below [`MIN_SHARPNESS`].
    Blurry,
    /// p95 - p5 luma spread below [`MIN_CONTRAST`].
    LowContrast,
}

impl QualityVerdict {
    /// Short English hint a UI can show for this verdict. A localized UI
    /// may translate per verdict instead of using this text directly.
    pub fn guidance(self) -> &'static str {
        match self {
            Self::Ready => "Ready to capture",
            Self::TooDark => "Too dark: add light or move toward a light source",
            Self::TooBrightOrGlare => "Too bright or glare: tilt the label or diffuse the light",
            Self::Blurry => "Blurry: hold steady and let the camera focus",
            Self::LowContrast => "Low contrast: fill the guide with the barcode and avoid shadows",
        }
    }
}

/// Metrics for one grayscale frame; see [`analyze`] for definitions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameQuality {
    /// Variance of the 4-neighbor Laplacian over interior pixels.
    pub sharpness: f32,
    /// Mean pixel value in `0.0..=255.0`.
    pub mean_luma: f32,
    /// `p95 - p5` of the luma histogram, in `0.0..=255.0`.
    pub contrast: f32,
    /// Fraction of pixels `>=` [`GLARE_PIXEL_MIN`], in `0.0..=1.0`.
    pub glare_fraction: f32,
    /// Threshold verdict derived from the other fields.
    pub verdict: QualityVerdict,
}

/// Analyze one row-major grayscale frame.
///
/// Returns `None` — and nothing else — when the dimensions disagree:
/// `width * height` overflows, is zero, or differs from `gray.len()`.
/// Frames smaller than 3x3 have no interior pixels, so their sharpness
/// is reported as 0 instead of rejecting them here.
///
/// Definitions, all computed in two O(n) passes with no frame-sized
/// allocation:
/// - `sharpness`: population variance of
///   `L = up + down + left + right - 4 * center` over interior pixels
///   (the 4-neighbor Laplacian). Flat or linearly ramped areas give 0;
///   hard edges give large values.
/// - `contrast`: `p95 - p5` from a 256-bin histogram (nearest rank:
///   the value at 0-based sorted index `(n - 1) * p / 100`), which
///   ignores a few stray black/white pixels.
/// - `glare_fraction`: share of pixels `>=` [`GLARE_PIXEL_MIN`].
///
/// Verdict precedence: `TooDark`, then `TooBrightOrGlare`, then
/// `LowContrast`, then `Blurry`, else `Ready`. The order matters for
/// degenerate frames: solid black must read as dark (not low-contrast)
/// and solid white as glare.
pub fn analyze(gray: &[u8], width: u32, height: u32) -> Option<FrameQuality> {
    let (w, h) = (width as usize, height as usize);
    let n = w.checked_mul(h)?;
    if n == 0 || gray.len() != n {
        return None;
    }
    let mut histogram = [0u32; 256];
    let mut sum = 0u64;
    let mut glare = 0u64;
    for &pixel in gray {
        histogram[pixel as usize] += 1;
        sum += u64::from(pixel);
        glare += u64::from(pixel >= GLARE_PIXEL_MIN);
    }
    let mean_luma = sum as f32 / n as f32;
    let glare_fraction = glare as f32 / n as f32;
    let contrast = f32::from(percentile(&histogram, n, 95) - percentile(&histogram, n, 5));
    let sharpness = laplacian_variance(gray, w, h);
    let verdict = if mean_luma < DARK_MEAN_MAX {
        QualityVerdict::TooDark
    } else if mean_luma > BRIGHT_MEAN_MIN || glare_fraction > GLARE_FRACTION_MAX {
        QualityVerdict::TooBrightOrGlare
    } else if contrast < MIN_CONTRAST {
        QualityVerdict::LowContrast
    } else if sharpness < MIN_SHARPNESS {
        QualityVerdict::Blurry
    } else {
        QualityVerdict::Ready
    };
    Some(FrameQuality {
        sharpness,
        mean_luma,
        contrast,
        glare_fraction,
        verdict,
    })
}

/// Nearest-rank percentile from a histogram: the value at 0-based
/// sorted index `(n - 1) * p / 100`.
fn percentile(histogram: &[u32; 256], n: usize, p: usize) -> u8 {
    let rank = (n - 1) * p / 100;
    let mut cumulative = 0usize;
    for (value, &count) in histogram.iter().enumerate() {
        cumulative += count as usize;
        if cumulative > rank {
            return value as u8;
        }
    }
    255
}

/// Population variance of the 4-neighbor Laplacian over interior
/// pixels, via `E[L^2] - E[L]^2` in `f64`. `L` fits in `[-1020, 1020]`,
/// so the sums stay exact for any frame that fits in memory.
fn laplacian_variance(gray: &[u8], w: usize, h: usize) -> f32 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let (mut sum, mut sum_sq, mut count) = (0f64, 0f64, 0f64);
    for y in 1..h - 1 {
        let row = y * w;
        for x in 1..w - 1 {
            let i = row + x;
            let lap = f64::from(gray[i - w])
                + f64::from(gray[i + w])
                + f64::from(gray[i - 1])
                + f64::from(gray[i + 1])
                - 4.0 * f64::from(gray[i]);
            sum += lap;
            sum_sq += lap * lap;
            count += 1.0;
        }
    }
    let mean = sum / count;
    ((sum_sq / count) - mean * mean).max(0.0) as f32
}

/// Detects a held-still scene: stable once `required_frames` consecutive
/// frames each differ from their predecessor by at most `max_mean_diff`.
///
/// Each frame is downsampled by rounded block averaging into a grid of
/// at most [`GRID_MAX_WIDTH`] x [`GRID_MAX_HEIGHT`] cells, and only that
/// grid (plus a same-sized scratch grid, swapped each frame) is kept —
/// never a full frame. `observe` still reads every pixel once, so it is
/// O(n) time but O(grid) memory with no per-frame allocation after the
/// first frame.
///
/// Streak semantics: the streak counts the current run of mutually
/// similar frames. The first valid frame seeds the tracker with a
/// streak of 1, a similar frame increments it, and a differing frame
/// restarts it at 1 (that frame is the first of a potential new run).
/// A size change also restarts at 1, malformed input resets to 0, and
/// the frame comparison is inclusive: `mean_diff <= max_mean_diff`
/// counts as similar, so identical frames pass even with a 0 threshold.
#[derive(Debug, Clone)]
pub struct StabilityTracker {
    required_frames: usize,
    max_mean_diff: f32,
    stable_count: usize,
    frame_width: u32,
    frame_height: u32,
    grid_width: usize,
    grid_height: usize,
    grid: Vec<u8>,
    scratch: Vec<u8>,
}

impl StabilityTracker {
    /// `required_frames` is clamped to at least 1 and `max_mean_diff`
    /// to `0.0..=255.0` (NaN becomes 0.0), so any input is usable.
    pub fn new(required_frames: usize, max_mean_diff: f32) -> Self {
        Self {
            required_frames: required_frames.max(1),
            max_mean_diff: if max_mean_diff.is_nan() {
                0.0
            } else {
                max_mean_diff.clamp(0.0, 255.0)
            },
            stable_count: 0,
            frame_width: 0,
            frame_height: 0,
            grid_width: 0,
            grid_height: 0,
            grid: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Feed one row-major grayscale frame; returns whether the scene is
    /// now stable (same as [`StabilityTracker::is_stable`] afterwards).
    /// Malformed input (zero or overflowing dimensions, length
    /// mismatch) resets the tracker and returns `false`.
    pub fn observe(&mut self, gray: &[u8], width: u32, height: u32) -> bool {
        let (w, h) = (width as usize, height as usize);
        let Some(n) = w.checked_mul(h) else {
            self.reset();
            return false;
        };
        if n == 0 || gray.len() != n {
            self.reset();
            return false;
        }
        let grid_w = w.min(GRID_MAX_WIDTH);
        let grid_h = h.min(GRID_MAX_HEIGHT);
        downsample(gray, w, h, grid_w, grid_h, &mut self.scratch);

        let comparable = width == self.frame_width
            && height == self.frame_height
            && grid_w == self.grid_width
            && grid_h == self.grid_height
            && self.grid.len() == self.scratch.len();
        if comparable {
            let total_diff: u32 = self
                .grid
                .iter()
                .zip(&self.scratch)
                .map(|(&a, &b)| u32::from(a.abs_diff(b)))
                .sum();
            let mean_diff = total_diff as f32 / self.grid.len() as f32;
            self.stable_count = if mean_diff <= self.max_mean_diff {
                self.stable_count.saturating_add(1)
            } else {
                1
            };
        } else {
            self.stable_count = 1;
        }
        std::mem::swap(&mut self.grid, &mut self.scratch);
        self.frame_width = width;
        self.frame_height = height;
        self.grid_width = grid_w;
        self.grid_height = grid_h;
        self.is_stable()
    }

    /// Forget the previous frame and streak; configuration is kept and
    /// grid buffers keep their capacity for reuse.
    pub fn reset(&mut self) {
        self.stable_count = 0;
        self.frame_width = 0;
        self.frame_height = 0;
        self.grid_width = 0;
        self.grid_height = 0;
        self.grid.clear();
        self.scratch.clear();
    }

    /// Current streak of consecutive similar frames (0 before the first
    /// valid frame or after [`StabilityTracker::reset`]). For UI
    /// progress such as `stable_count / required_frames`.
    pub fn stable_count(&self) -> usize {
        self.stable_count
    }

    /// Streak length at which the scene counts as stable.
    pub fn required_frames(&self) -> usize {
        self.required_frames
    }

    /// Whether the current streak has reached `required_frames`.
    pub fn is_stable(&self) -> bool {
        self.stable_count >= self.required_frames
    }
}

/// Rounded block-average downsample into `out` (resized to
/// `grid_w * grid_h`, reusing its capacity). Cell `(gx, gy)` averages
/// source columns `[gx * w / grid_w, (gx + 1) * w / grid_w)` and the
/// analogous rows; because the grid never exceeds the frame, every
/// block is at least 1x1 and every pixel is read exactly once.
fn downsample(gray: &[u8], w: usize, h: usize, grid_w: usize, grid_h: usize, out: &mut Vec<u8>) {
    out.clear();
    out.resize(grid_w * grid_h, 0);
    for gy in 0..grid_h {
        let (y0, y1) = (gy * h / grid_h, (gy + 1) * h / grid_h);
        for gx in 0..grid_w {
            let (x0, x1) = (gx * w / grid_w, (gx + 1) * w / grid_w);
            let mut sum = 0u64;
            for y in y0..y1 {
                sum += gray[y * w + x0..y * w + x1]
                    .iter()
                    .map(|&p| u64::from(p))
                    .sum::<u64>();
            }
            let count = ((x1 - x0) * (y1 - y0)) as u64;
            out[gy * grid_w + gx] = ((sum + count / 2) / count) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, value: u8) -> Vec<u8> {
        vec![value; w * h]
    }

    /// One-pixel checkerboard in two mid-range tones (no clipping).
    fn checkerboard(w: usize, h: usize) -> Vec<u8> {
        let mut gray = vec![0; w * h];
        for y in 0..h {
            for x in 0..w {
                gray[y * w + x] = if (x + y) % 2 == 0 { 20 } else { 200 };
            }
        }
        gray
    }

    /// 3x3 box blur with edge clamping (test helper; allocation is fine here).
    fn box_blur3(gray: &[u8], w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![0; gray.len()];
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0u32;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                        let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                        sum += u32::from(gray[sy * w + sx]);
                    }
                }
                out[y * w + x] = (sum / 9) as u8;
            }
        }
        out
    }

    #[test]
    fn rejects_mismatched_dimensions_only() {
        assert_eq!(analyze(&[0; 15], 4, 4), None);
        assert_eq!(analyze(&[0; 17], 4, 4), None);
        assert_eq!(analyze(&[], 0, 0), None);
        assert!(analyze(&[0; 4], 2, 2).is_some()); // <3x3: sharpness 0
        assert_eq!(analyze(&[128; 4], 2, 2).unwrap().sharpness, 0.0);
    }

    #[test]
    fn solid_black_is_too_dark_and_solid_white_is_glare() {
        let black = analyze(&solid(32, 24, 0), 32, 24).unwrap();
        assert_eq!(black.verdict, QualityVerdict::TooDark);
        assert_eq!(black.mean_luma, 0.0);

        let white = analyze(&solid(32, 24, 255), 32, 24).unwrap();
        assert_eq!(white.verdict, QualityVerdict::TooBrightOrGlare);
        assert_eq!(white.mean_luma, 255.0);
        assert_eq!(white.glare_fraction, 1.0);

        // Exactly at the glare pixel bound counts; one step below does not.
        assert_eq!(
            analyze(&solid(8, 8, 250), 8, 8).unwrap().glare_fraction,
            1.0
        );
        assert_eq!(
            analyze(&solid(8, 8, 249), 8, 8).unwrap().glare_fraction,
            0.0
        );
    }

    #[test]
    fn uniform_mid_gray_is_low_contrast() {
        let q = analyze(&solid(32, 24, 128), 32, 24).unwrap();
        assert_eq!(q.verdict, QualityVerdict::LowContrast);
        assert_eq!(q.contrast, 0.0);
        assert_eq!(q.sharpness, 0.0);
        assert_eq!(q.mean_luma, 128.0);
    }

    #[test]
    fn sharp_checkerboard_beats_its_blurred_copy_and_is_ready() {
        let sharp = checkerboard(48, 32);
        let blurred = box_blur3(&sharp, 48, 32);
        let sharp_q = analyze(&sharp, 48, 32).unwrap();
        let blurred_q = analyze(&blurred, 48, 32).unwrap();
        assert!(
            sharp_q.sharpness > blurred_q.sharpness,
            "sharp={} blurred={}",
            sharp_q.sharpness,
            blurred_q.sharpness
        );
        assert_eq!(sharp_q.verdict, QualityVerdict::Ready);
        assert_eq!(sharp_q.contrast, 180.0); // tones 20 and 200
        assert_eq!(sharp_q.glare_fraction, 0.0);
    }

    #[test]
    fn smooth_ramp_is_blurry_despite_high_contrast() {
        let (w, h) = (64usize, 16usize);
        let mut ramp = vec![0; w * h];
        for y in 0..h {
            for x in 0..w {
                ramp[y * w + x] = (x * 255 / (w - 1)) as u8;
            }
        }
        let q = analyze(&ramp, w as u32, h as u32).unwrap();
        assert!(q.contrast >= MIN_CONTRAST, "contrast={}", q.contrast);
        assert_eq!(q.verdict, QualityVerdict::Blurry);
    }

    #[test]
    fn every_verdict_has_guidance_text() {
        for verdict in [
            QualityVerdict::Ready,
            QualityVerdict::TooDark,
            QualityVerdict::TooBrightOrGlare,
            QualityVerdict::Blurry,
            QualityVerdict::LowContrast,
        ] {
            assert!(!verdict.guidance().is_empty(), "{verdict:?}");
        }
    }

    #[test]
    fn tracker_stabilizes_on_identical_frames_and_restarts_on_change() {
        let a = solid(64, 48, 100);
        let b = solid(64, 48, 200);
        let mut tracker = StabilityTracker::new(3, 5.0);
        assert_eq!(tracker.required_frames(), 3);
        assert_eq!(tracker.stable_count(), 0);
        assert!(!tracker.observe(&a, 64, 48));
        assert_eq!(tracker.stable_count(), 1);
        assert!(!tracker.observe(&a, 64, 48));
        assert_eq!(tracker.stable_count(), 2);
        assert!(tracker.observe(&a, 64, 48));
        assert_eq!(tracker.stable_count(), 3);
        assert!(tracker.is_stable());

        // A clearly different frame restarts the streak as a new run of 1.
        assert!(!tracker.observe(&b, 64, 48));
        assert_eq!(tracker.stable_count(), 1);
        assert!(!tracker.observe(&b, 64, 48));
        assert!(tracker.observe(&b, 64, 48));

        tracker.reset();
        assert_eq!(tracker.stable_count(), 0);
        assert!(!tracker.is_stable());
        assert!(!tracker.observe(&b, 64, 48));
        assert_eq!(tracker.stable_count(), 1);
    }

    #[test]
    fn tracker_tolerates_small_drift_and_rejects_bad_input() {
        let mut tracker = StabilityTracker::new(2, 5.0);
        assert!(!tracker.observe(&solid(64, 48, 100), 64, 48));
        // Mean diff of 3 stays under the inclusive 5.0 threshold.
        assert!(tracker.observe(&solid(64, 48, 103), 64, 48));

        // Malformed input resets instead of comparing across the gap.
        assert!(!tracker.observe(&[0; 10], 64, 48));
        assert_eq!(tracker.stable_count(), 0);
        assert!(!tracker.observe(&solid(64, 48, 103), 64, 48));

        // A size change restarts the streak even with identical tones.
        let mut tracker = StabilityTracker::new(2, 5.0);
        assert!(!tracker.observe(&solid(64, 48, 100), 64, 48));
        assert!(!tracker.observe(&solid(32, 24, 100), 32, 24));
        assert_eq!(tracker.stable_count(), 1);
        assert!(tracker.observe(&solid(32, 24, 100), 32, 24));

        // Identical frames pass even a zero threshold (inclusive bound).
        let mut strict = StabilityTracker::new(2, 0.0);
        assert!(!strict.observe(&solid(16, 16, 7), 16, 16));
        assert!(strict.observe(&solid(16, 16, 7), 16, 16));
    }
}
