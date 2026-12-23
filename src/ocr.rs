use crate::{
    frame::Frame,
    glyph,
    number::Digits,
    process::{self, Managed},
};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Reading {
    Agreed(Digits),
    Uncertain(Digits),
    Conflict(Digits, Digits),
    Ambiguous,
    Empty,
    Unavailable,
    Failed,
    /// Ink touches the guided crop border: digits are cut off.
    Clipped,
}

/// All operations, including spawning the optional OCR engine, stay off the UI thread.
pub struct Job {
    result: Receiver<Reading>,
    cancelled: Arc<AtomicBool>,
    started: Instant,
}

impl Job {
    pub fn start(frame: Arc<Frame>) -> Self {
        let (sender, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        // If thread creation fails the sender is dropped and poll reports failure.
        let _ = thread::Builder::new()
            .name("digit-ocr".into())
            .spawn(move || {
                let _ = sender.send(recognize(&frame, &flag));
            });
        Self {
            result,
            cancelled,
            started: Instant::now(),
        }
    }

    pub fn poll(&self) -> Option<Reading> {
        if self.started.elapsed() >= Duration::from_secs(8) {
            return Some(Reading::Failed);
        }
        match self.result.try_recv() {
            Ok(reading) => Some(reading),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Reading::Failed),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Otsu's method. A uniform or very low contrast crop is not evidence for a digit.
fn threshold(gray: &[u8]) -> Option<u8> {
    let mut bins = [0_u32; 256];
    let mut total = 0_u64;
    for &pixel in gray {
        bins[pixel as usize] += 1;
        total += u64::from(pixel);
    }
    let lo = bins.iter().position(|&n| n > 0)?;
    let hi = bins.iter().rposition(|&n| n > 0)?;
    if hi - lo < 20 {
        return None;
    }
    let mut count = 0_u32;
    let mut sum = 0_u64;
    let mut best = 0.0;
    let mut cutoff = lo;
    for (level, &frequency) in bins.iter().enumerate().take(hi).skip(lo) {
        count += frequency;
        sum += level as u64 * u64::from(frequency);
        let left = f64::from(count);
        let right = gray.len() as f64 - left;
        let difference = sum as f64 / left - (total - sum) as f64 / right;
        let score = left * right * difference * difference;
        if score > best {
            best = score;
            cutoff = level;
        }
    }
    Some(cutoff as u8)
}

/// Bradley adaptive binarization kept for unit-test comparison against global Otsu.
#[cfg(test)]
fn adaptive_binarize(gray: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut integral = vec![0u64; (width + 1) * (height + 1)];
    for y in 0..height {
        let mut row_sum = 0u64;
        for x in 0..width {
            row_sum += u64::from(gray[y * width + x]);
            integral[(y + 1) * (width + 1) + x + 1] = integral[y * (width + 1) + x + 1] + row_sum;
        }
    }
    let window = ((height / 8) | 1).clamp(15, 51);
    let half = window / 2;
    let mut out = vec![255u8; gray.len()];
    for y in 0..height {
        let y0 = y.saturating_sub(half);
        let y1 = (y + half + 1).min(height);
        for x in 0..width {
            let x0 = x.saturating_sub(half);
            let x1 = (x + half + 1).min(width);
            let sum = integral[y1 * (width + 1) + x1] + integral[y0 * (width + 1) + x0]
                - integral[y0 * (width + 1) + x1]
                - integral[y1 * (width + 1) + x0];
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let pixel = u64::from(gray[y * width + x]);
            // ink when pixel * 100 < mean * 85, without float math
            if pixel * 100 * count < sum * 85 {
                out[y * width + x] = 0;
            }
        }
    }
    out
}

/// True when ink reaches the guided-crop border, so part of at least
/// one digit almost certainly sits outside the OCR region.
fn touches_edge(binary: &[u8], width: usize, height: usize) -> bool {
    if width < 4 || height < 4 || binary.len() != width * height {
        return false;
    }
    let edge_ink = |x: usize, y: usize| binary[y * width + x] < 128;
    let column_ink = |x: usize| (0..height).filter(|&y| edge_ink(x, y)).count();
    let row_ink = |y: usize| (0..width).filter(|&x| edge_ink(x, y)).count();
    [0, 1, width - 2, width - 1]
        .into_iter()
        .map(column_ink)
        .chain([0, 1, height - 2, height - 1].into_iter().map(row_ink))
        .sum::<usize>()
        > 4
}

/// Nearest-neighbour 2x upscale with a white border, the shape the
/// second Tesseract attempt works best on for thin strokes.
fn upscale_pad(binary: &[u8], width: usize, height: usize) -> (Vec<u8>, u32, u32) {
    const PAD: usize = 16;
    let out_w = width * 2 + PAD * 2;
    let out_h = height * 2 + PAD * 2;
    let mut out = vec![255u8; out_w * out_h];
    for y in 0..height {
        for x in 0..width {
            let value = binary[y * width + x];
            for dy in 0..2 {
                for dx in 0..2 {
                    out[(y * 2 + PAD + dy) * out_w + x * 2 + PAD + dx] = value;
                }
            }
        }
    }
    (out, out_w as u32, out_h as u32)
}

fn executable() -> Option<&'static Path> {
    #[cfg(windows)]
    const CANDIDATES: &[&str] = &[r"C:\Program Files\Tesseract-OCR\tesseract.exe"];
    #[cfg(target_os = "macos")]
    const CANDIDATES: &[&str] = &["/opt/homebrew/bin/tesseract", "/usr/local/bin/tesseract"];
    #[cfg(not(any(windows, target_os = "macos")))]
    const CANDIDATES: &[&str] = &["/usr/bin/tesseract", "/usr/local/bin/tesseract"];
    CANDIDATES.iter().map(Path::new).find(|path| path.is_file())
}

const MAX_OUTPUT: usize = 32 * 1024;

/// Exactly one word with an intact ASCII representation. Never trim,
/// concatenate OCR tokens, or coerce letters into similar-looking digits.
fn parse_tsv(output: &[u8]) -> Reading {
    if output.len() > MAX_OUTPUT {
        return Reading::Failed;
    }
    let Ok(text) = std::str::from_utf8(output) else {
        return Reading::Failed;
    };
    let mut lines = text.lines();
    if !lines
        .next()
        .is_some_and(|line| line.starts_with("level\tpage_num\t") && line.ends_with("\tconf\ttext"))
    {
        return Reading::Failed;
    }
    let mut word = None;
    for line in lines {
        let mut fields = line.splitn(12, '\t');
        match fields.next() {
            Some("1" | "2" | "3" | "4") => continue,
            Some("5") if word.is_some() => return Reading::Ambiguous,
            Some("5") => (),
            _ => return Reading::Failed,
        }
        let confidence = fields.nth(9).and_then(|s| s.parse::<f32>().ok());
        let Some(score) = confidence.filter(|s| (0.0..=100.0).contains(s)) else {
            return Reading::Failed;
        };
        let Some(value) = fields.next() else {
            return Reading::Failed;
        };
        let Ok(number) = Digits::parse(value) else {
            return Reading::Ambiguous;
        };
        word = Some(if score >= 85.0 {
            Reading::Agreed(number)
        } else {
            Reading::Uncertain(number)
        });
    }
    word.unwrap_or(Reading::Empty)
}

/// Parse a single digit word from Tesseract TSV only when its confidence is
/// at least `min_conf`, discarding forced-whitelist 0%-confidence guesses.
fn parse_tsv_min_conf(output: &[u8], min_conf: f32) -> Option<Digits> {
    if output.len() > MAX_OUTPUT {
        return None;
    }
    let text = std::str::from_utf8(output).ok()?;
    let mut lines = text.lines();
    if !lines
        .next()
        .is_some_and(|line| line.starts_with("level\tpage_num\t") && line.ends_with("\tconf\ttext"))
    {
        return None;
    }
    let mut word = None;
    for line in lines {
        let mut fields = line.splitn(12, '\t');
        match fields.next() {
            Some("1" | "2" | "3" | "4") => continue,
            Some("5") if word.is_some() => return None,
            Some("5") => (),
            _ => return None,
        }
        let score = fields
            .nth(9)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|s| (0.0..=100.0).contains(s))?;
        let value = fields.next()?;
        if score < min_conf {
            return None;
        }
        let number = Digits::parse(value).ok()?;
        word = Some(number);
    }
    word
}

fn tesseract_raw(
    gray: Vec<u8>,
    w: u32,
    h: u32,
    psm: &str,
    whitelist: bool,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Reading> {
    let Some(path) = executable() else {
        return Err(Reading::Unavailable);
    };
    // Use a trusted absolute location, fixed arguments, no shell and no
    // working-directory config files. Send only the region of interest.
    let mut command = process::command(path);
    command
        .current_dir(path.parent().unwrap_or(path))
        .env_remove("TESSDATA_PREFIX")
        .env("OMP_THREAD_LIMIT", "1")
        .args([
            "stdin",
            "stdout",
            "--psm",
            psm,
            "-l",
            "eng",
            "-c",
            "tessedit_create_tsv=1",
        ]);
    if whitelist {
        command.args(["-c", "tessedit_char_whitelist=0123456789"]);
    }
    let Ok(mut child) = Managed::spawn(&mut command) else {
        return Err(Reading::Unavailable);
    };
    let (Some(mut input), Some(mut output)) = (child.0.stdin.take(), child.0.stdout.take()) else {
        return Err(Reading::Failed);
    };
    let (send, receive) = mpsc::sync_channel(1);
    let transfer = thread::Builder::new()
        .name("ocr-pipe".into())
        .spawn(move || {
            let mut data = Vec::new();
            if write!(input, "P5\n{w} {h}\n255\n")
                .and_then(|_| input.write_all(&gray))
                .is_err()
            {
                return;
            }
            drop(input);
            if output
                .by_ref()
                .take((MAX_OUTPUT + 1) as u64)
                .read_to_end(&mut data)
                .is_ok()
            {
                let _ = send.send(data);
            }
        });
    if transfer.is_err() {
        return Err(Reading::Failed);
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && !cancelled.load(Ordering::Acquire) {
        match child.0.try_wait() {
            Ok(Some(status)) if status.success() => {
                return receive
                    .recv_timeout(Duration::from_secs(1))
                    .map_err(|_| Reading::Failed);
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            _ => return Err(Reading::Failed),
        }
    }
    Err(Reading::Failed)
}

fn tesseract_with(
    gray: Vec<u8>,
    w: u32,
    h: u32,
    psm: &str,
    whitelist: bool,
    cancelled: &AtomicBool,
) -> Reading {
    match tesseract_raw(gray, w, h, psm, whitelist, cancelled) {
        Ok(data) => parse_tsv(&data),
        Err(error) => error,
    }
}

/// Run whitelisted Tesseract on the isolated dominant digit line, keeping only
/// readings with confidence >= 55% so forced-whitelist 0% guesses on
/// handwriting do not create spurious conflicts against the stroke matcher.
fn tesseract_cleaned_line(
    stroke_binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
    started: Instant,
    cancelled: &AtomicBool,
) -> Option<Digits> {
    const MIN_CONFIDENCE: f32 = 55.0;
    let (mut mask, mut mw, mut mh) =
        glyph::clean_dominant_line_mask(stroke_binary, width, height, full_frame)?;
    if mh < 90 {
        (mask, mw, mh) = upscale_pad(&mask, mw as usize, mh as usize);
    }
    for psm in ["7", "8"] {
        if started.elapsed() >= Duration::from_secs(6) || cancelled.load(Ordering::Acquire) {
            break;
        }
        if let Ok(data) = tesseract_raw(mask.clone(), mw, mh, psm, true, cancelled)
            && let Some(digits) = parse_tsv_min_conf(&data, MIN_CONFIDENCE)
        {
            return Some(digits);
        }
    }
    None
}

fn tesseract(gray: Vec<u8>, w: u32, h: u32, cancelled: &AtomicBool) -> Reading {
    tesseract_with(gray, w, h, "7", false, cancelled)
}

fn compare(native: Reading, shape: Option<Digits>) -> Reading {
    match (native, shape) {
        (Reading::Agreed(a) | Reading::Uncertain(a), Some(b)) if a != b => Reading::Conflict(a, b),
        (Reading::Agreed(a) | Reading::Uncertain(a), Some(_)) => Reading::Agreed(a),
        (Reading::Empty | Reading::Unavailable | Reading::Failed, Some(value)) => {
            Reading::Uncertain(value)
        }
        // A single shape match cannot resolve extra words or non-digit text.
        (native, _) => native,
    }
}

/// Suggestion pool for readings the strict pipeline could not settle.
/// Distinct candidates become a visible conflict; a single candidate
/// is only ever a suggestion the human must still verify, never an
/// agreed reading.
fn combine_fallback(current: &Reading, candidates: [Option<Digits>; 3]) -> Option<Reading> {
    let mut pool: Vec<Digits> = Vec::new();
    if let Reading::Uncertain(value) = current {
        pool.push(value.clone());
    }
    for candidate in candidates.into_iter().flatten() {
        if !pool.contains(&candidate) {
            pool.push(candidate);
        }
    }
    match pool.len() {
        0 => None,
        1 => Some(Reading::Uncertain(pool.remove(0))),
        _ => Some(Reading::Conflict(pool.remove(0), pool.remove(0))),
    }
}

/// True when the dominant digit line touches the crop boundary (rather than an
/// unrelated smudge or finger in the corner), falling back to raw border ink
/// when no line can be isolated.
fn line_touches_edge(stroke_binary: &[u8], width: usize, height: usize) -> bool {
    if let Some((lx, ly, lw, lh)) =
        glyph::locate_dominant_line_box(stroke_binary, width, height, false)
    {
        lx <= 1 || ly <= 1 || lx + lw + 2 >= width || ly + lh + 2 >= height
    } else {
        touches_edge(stroke_binary, width, height)
    }
}

fn recognize_region(
    gray: Vec<u8>,
    region_width: u32,
    region_height: u32,
    cancelled: &AtomicBool,
    started: Instant,
    skip_clipped_check: bool,
) -> Reading {
    let (width, height) = (region_width as usize, region_height as usize);

    // Uniform or near-uniform crops stay an immediate Empty, exactly
    // as before: there is no digit evidence to rescue.
    let Some(cutoff) = threshold(&gray) else {
        return Reading::Empty;
    };
    // Global Otsu stays primary for clean printed sheets; two-sided stroke
    // binarization rescues uneven lighting and ignores paper-edge borders.
    let stroke_binary = glyph::stroke_binarize(&gray, region_width, region_height);
    let global_binary: Vec<_> = gray
        .iter()
        .map(|&p| if p <= cutoff { 0 } else { 255 })
        .collect();
    let global_shapes = glyph::recognize(&global_binary, region_width);
    let shapes = global_shapes.or_else(|| glyph::recognize(&stroke_binary, region_width));
    if cancelled.load(Ordering::Acquire) {
        return Reading::Failed;
    }
    let result = compare(
        tesseract(gray.clone(), region_width, region_height, cancelled),
        shapes.clone(),
    );
    if matches!(result, Reading::Agreed(_)) || cancelled.load(Ordering::Acquire) {
        return result;
    }

    // Check clipping on the dominant digit line (not raw local-mean edges or
    // corner smudges). If digits reach the guided crop edge, report Clipped so
    // `recognize` can attempt full-frame line rescue before giving up.
    if !skip_clipped_check && line_touches_edge(&stroke_binary, width, height) {
        return Reading::Clipped;
    }

    let handwritten = glyph::recognize_handwritten(&gray, region_width);
    let mut retried = None;
    if started.elapsed() < Duration::from_secs(4) && !cancelled.load(Ordering::Acquire) {
        retried = tesseract_cleaned_line(&stroke_binary, width, height, false, started, cancelled);
    }
    combine_fallback(&result, [retried, handwritten, shapes]).unwrap_or(result)
}

fn expand_line_box(
    left: usize,
    top: usize,
    bw: usize,
    bh: usize,
    width: usize,
    height: usize,
) -> (usize, usize, usize, usize) {
    let margin = (bh / 3).max(16);
    let x = left.saturating_sub(margin);
    let y = top.saturating_sub(margin);
    (
        x,
        y,
        (left + bw + margin).min(width) - x,
        (top + bh + margin).min(height) - y,
    )
}

/// Find the dominant text line anywhere in a full frame. Digits written
/// larger than the guided crop, or above it, never reach the guided OCR
/// region at all, so when the guided reading settles nothing this
/// locator offers the whole frame as a second chance. Returns the
/// line bounding box `(x, y, width, height)` expanded by a margin.
#[cfg(test)]
fn locate_line(binary: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
    let (left, top, bw, bh) = locate_tight_line(binary, width, height)?;
    Some(expand_line_box(left, top, bw, bh, width, height))
}

fn locate_tight_line(
    binary: &[u8],
    width: usize,
    height: usize,
) -> Option<(usize, usize, usize, usize)> {
    let (left, top, bw, bh) = glyph::locate_dominant_line_box(binary, width, height, true)?;
    if !(height / 12..=height * 4 / 5).contains(&bh) || bw < bh / 4 || bw > width * 95 / 100 {
        return None;
    }
    Some((left, top, bw, bh))
}

fn recognize(frame: &Frame, cancelled: &AtomicBool) -> Reading {
    let started = Instant::now();
    let region = frame.region();
    let result = recognize_region(
        frame.gray_region(),
        region.width,
        region.height,
        cancelled,
        started,
        false,
    );
    let settled = matches!(
        result,
        Reading::Agreed(_) | Reading::Uncertain(_) | Reading::Conflict(_, _)
    );
    if settled || cancelled.load(Ordering::Acquire) {
        return result;
    }

    // Guided crop found nothing usable. A number written larger than
    // the guides, or placed above/below them, may still be intact in the
    // full frame: binarize once on the full frame (keeping outer-border noise
    // filtering active) and try direct full-frame readers before falling back
    // to a re-cropped printed-sheet pass.
    let (frame_w, frame_h) = (frame.width() as usize, frame.height() as usize);
    let (full_strokes, bin_w, bin_h, scale) = if frame_h < 360 && frame_w <= 2048 {
        let (up, up_w, up_h) =
            glyph::upscale_gray_2x(frame.pixels(), frame.width(), frame.height());
        let up_strokes = glyph::stroke_binarize(&up, up_w, up_h);
        (up_strokes, up_w as usize, up_h as usize, 2usize)
    } else {
        let full_strokes = glyph::stroke_binarize(frame.pixels(), frame.width(), frame.height());
        (full_strokes, frame_w, frame_h, 1usize)
    };
    let Some((raw_lx, raw_ly, raw_lw, raw_lh)) = locate_tight_line(&full_strokes, bin_w, bin_h)
    else {
        return result;
    };
    let (lx, ly, lw, lh) = if scale == 2 {
        let x = raw_lx / 2;
        let y = raw_ly / 2;
        let r = (raw_lx + raw_lw).div_ceil(2).min(frame_w);
        let b = (raw_ly + raw_lh).div_ceil(2).min(frame_h);
        (x, y, r.saturating_sub(x), b.saturating_sub(y))
    } else {
        (raw_lx, raw_ly, raw_lw, raw_lh)
    };
    // Compare the tight ink box against the guide: if all ink was already
    // inside the guide (e.g. genuinely clipped at the guide with blank borders),
    // expanding by a margin would not recover any missing strokes.
    let inside_guide = lx >= region.x as usize
        && ly >= region.y as usize
        && lx + lw <= (region.x + region.width) as usize
        && ly + lh <= (region.y + region.height) as usize;
    if inside_guide {
        return result;
    }

    let full_handwritten = glyph::recognize_handwritten_binary(&full_strokes, bin_w, bin_h, true);
    let full_tess =
        if started.elapsed() < Duration::from_secs(4) && !cancelled.load(Ordering::Acquire) {
            tesseract_cleaned_line(&full_strokes, bin_w, bin_h, true, started, cancelled)
        } else {
            None
        };
    if let Some(rescued) = combine_fallback(&Reading::Empty, [full_tess, full_handwritten, None]) {
        return rescued;
    }

    let (x, y, w, h) = expand_line_box(lx, ly, lw, lh, frame_w, frame_h);
    let mut crop = Vec::with_capacity(w * h);
    for row in y..y + h {
        let first = row * frame_w + x;
        crop.extend_from_slice(&frame.pixels()[first..first + w]);
    }
    let located = recognize_region(crop, w as u32, h as u32, cancelled, started, true);
    // Any number rescued outside the green guide corners is always marked
    // Uncertain (or Conflict) so the operator verifies every digit before
    // generating a barcode.
    match located {
        Reading::Agreed(digits) | Reading::Uncertain(digits) => Reading::Uncertain(digits),
        Reading::Conflict(a, b) => Reading::Conflict(a, b),
        _ => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet;

    fn tsv(value: &str, score: &str) -> String {
        format!(
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\r\n5\t1\t1\t1\t1\t1\t1\t1\t1\t1\t{score}\t{value}\r\n"
        )
    }

    #[test]
    fn confidence_and_conflicts_preserve_exact_text() {
        let parsed = |score| parse_tsv(tsv("00012", score).as_bytes());
        let expected = Digits::parse("00012").unwrap();
        assert_eq!(parsed("93.1"), Reading::Agreed(expected.clone()));
        assert_eq!(parsed("40"), Reading::Uncertain(expected.clone()));
        let other = Digits::parse("12").unwrap();
        assert_eq!(
            compare(parsed("95"), Some(other.clone())),
            Reading::Conflict(expected, other)
        );
    }

    #[test]
    fn a_fallback_must_not_join_multiple_words() {
        let multi = tsv("00", "95") + "5\t1\t1\t1\t1\t2\t1\t1\t1\t1\t97\t34\n";
        let digits = Digits::parse("0034").unwrap();
        assert_eq!(
            compare(parse_tsv(multi.as_bytes()), Some(digits.clone())),
            Reading::Ambiguous
        );
        assert_eq!(
            compare(Reading::Unavailable, Some(digits.clone())),
            Reading::Uncertain(digits)
        );
    }

    #[test]
    fn reject_bad_ocr_output() {
        for word in ["1 2", "12-3", "12\t3", "I23", &"0".repeat(49)] {
            assert_eq!(parse_tsv(tsv(word, "90").as_bytes()), Reading::Ambiguous);
        }
        let multi = tsv("12", "92") + "5\t1\t1\t1\t1\t2\t1\t1\t1\t1\t97\t34\n";
        assert_eq!(parse_tsv(multi.as_bytes()), Reading::Ambiguous);
        for bad in [
            tsv("12", "NaN"),
            tsv("12", "101"),
            "x".repeat(MAX_OUTPUT + 1),
        ] {
            assert_eq!(parse_tsv(bad.as_bytes()), Reading::Failed);
        }
        assert_eq!(parse_tsv(&[255]), Reading::Failed);
    }

    #[test]
    fn reject_blank_accept_bimodal() {
        assert_eq!(threshold(&[]), None);
        assert_eq!(threshold(&[7; 200]), None);
        assert_eq!(threshold(&[243, 250, 255]), None);
        assert!(matches!(
            threshold(&[40, 41, 39, 200, 204, 197]),
            Some(41..197)
        ));
    }

    #[test]
    fn adaptive_binarization_survives_an_illumination_gradient() {
        // Paper that darkens from 230 on the right to 100 on the left,
        // with two pencil-dark strokes at a fixed offset below the
        // local background. A global cutoff must classify most of the
        // shaded side as ink; the adaptive window must not.
        let (width, height) = (240usize, 60usize);
        let mut gray = vec![0u8; width * height];
        for y in 0..height {
            for x in 0..width {
                let background = 100 + x * 130 / width;
                let on_stroke =
                    (20..26).contains(&y) && ((30..36).contains(&x) || (190..196).contains(&x));
                gray[y * width + x] = if on_stroke {
                    (background - 55) as u8
                } else {
                    background as u8
                };
            }
        }
        let ink_fraction = |binary: &[u8]| {
            binary.iter().filter(|&&p| p < 128).count() as f32 / binary.len() as f32
        };
        let cutoff = threshold(&gray).unwrap();
        let global: Vec<_> = gray
            .iter()
            .map(|&p| if p <= cutoff { 0 } else { 255 })
            .collect();
        let adaptive = adaptive_binarize(&gray, width, height);
        assert!(ink_fraction(&global) > 0.30, "global keeps the bug");
        assert!(ink_fraction(&adaptive) < 0.05, "adaptive keeps paper white");
        assert_eq!(adaptive[23 * width + 33], 0, "left stroke is ink");
        assert_eq!(adaptive[23 * width + 193], 0, "right stroke is ink");
        assert_eq!(adaptive[50 * width + 10], 255, "shaded paper stays paper");
    }

    #[test]
    fn ink_on_the_crop_border_is_clipped() {
        let (width, height) = (40usize, 20usize);
        let mut binary = vec![255u8; width * height];
        assert!(!touches_edge(&binary, width, height));
        for y in 5..12 {
            binary[y * width + width - 1] = 0;
        }
        assert!(touches_edge(&binary, width, height));
    }

    #[test]
    fn fallback_pool_suggests_or_conflicts_but_never_agrees() {
        let digits = |text: &str| Digits::parse(text).unwrap();
        assert_eq!(
            combine_fallback(&Reading::Ambiguous, [None, Some(digits("123")), None]),
            Some(Reading::Uncertain(digits("123")))
        );
        assert_eq!(
            combine_fallback(
                &Reading::Empty,
                [Some(digits("123")), Some(digits("128")), None]
            ),
            Some(Reading::Conflict(digits("123"), digits("128")))
        );
        assert_eq!(
            combine_fallback(&Reading::Ambiguous, [None, None, None]),
            None
        );
        assert_eq!(
            combine_fallback(
                &Reading::Uncertain(digits("42")),
                [Some(digits("42")), None, None]
            ),
            Some(Reading::Uncertain(digits("42")))
        );
    }

    #[test]
    fn locate_line_finds_digits_outside_the_guided_crop() {
        let (width, height) = (200usize, 120usize);
        let mut binary = vec![255u8; width * height];
        assert!(locate_line(&binary, width, height).is_none());
        let block = |binary: &mut [u8], x0: usize, y0: usize| {
            // Hollow stroke rectangles: solid blocks are background
            // blobs to the locator, digit strokes are outlines.
            for y in y0..y0 + 30 {
                for x in x0..x0 + 12 {
                    if y == y0 || y == y0 + 29 || x == x0 || x == x0 + 11 {
                        binary[y * width + x] = 0;
                    }
                }
            }
        };
        block(&mut binary, 10, 8);
        block(&mut binary, 34, 10);
        let (x, y, w, h) = locate_line(&binary, width, height).unwrap();
        assert!(
            x <= 10 && y <= 8,
            "box must cover both blocks: {:?}",
            (x, y, w, h)
        );
        assert!(x + w >= 46 && y + h >= 40);
    }

    #[test]
    fn locate_line_ignores_a_full_height_background_edge() {
        let (width, height) = (100usize, 80usize);
        let mut binary = vec![255u8; width * height];
        for row in binary.chunks_mut(width) {
            row[4] = 0;
        }
        assert!(locate_line(&binary, width, height).is_none());
    }

    #[test]
    fn parse_tsv_min_conf_rejects_low_confidence_whitelist_guesses() {
        assert_eq!(parse_tsv_min_conf(tsv("2", "0.0").as_bytes(), 55.0), None);
        assert_eq!(
            parse_tsv_min_conf(tsv("23456", "40.0").as_bytes(), 55.0),
            None
        );
        assert_eq!(
            parse_tsv_min_conf(tsv("00123", "80.0").as_bytes(), 55.0),
            Some(Digits::parse("00123").unwrap())
        );
    }

    #[test]
    fn dark_desk_borders_do_not_trigger_false_clipped_on_printed_sheet() {
        let base = sheet::sample("0012345678").unwrap();
        let (w, h) = (base.width() as usize, base.height() as usize);
        let mut pixels = base.pixels().to_vec();
        // Put dark desk edges inside the 83%-wide guided region (x = 80..880).
        for y in 0..h {
            for x in 0..120 {
                pixels[y * w + x] = 25;
            }
            for x in (w - 120)..w {
                pixels[y * w + x] = 25;
            }
        }
        let frame = Frame::new(base.width(), base.height(), pixels).unwrap();
        let reading = recognize(&frame, &AtomicBool::new(false));
        assert!(
            matches!(
                &reading,
                Reading::Agreed(d) | Reading::Uncertain(d) if d.as_str() == "0012345678"
            ),
            "expected 0012345678 despite desk borders, got {reading:?}"
        );
    }

    #[test]
    fn digits_above_guide_are_rescued_as_uncertain() {
        let base = sheet::sample("0012345678").unwrap();
        let (w, h) = (base.width() as usize, base.height() as usize);
        // Shift the rendered digits upward so they sit partially above height/3 (160).
        let mut pixels = vec![249u8; w * h];
        let shift = 110usize;
        for y in shift..h {
            let src = y * w;
            let dst = (y - shift) * w;
            pixels[dst..dst + w].copy_from_slice(&base.pixels()[src..src + w]);
        }
        let frame = Frame::new(base.width(), base.height(), pixels).unwrap();
        let reading = recognize(&frame, &AtomicBool::new(false));
        assert_eq!(
            reading,
            Reading::Uncertain(Digits::parse("0012345678").unwrap())
        );
    }

    #[test]
    fn digits_genuinely_cut_off_with_no_outer_ink_stay_clipped() {
        let (w, h) = (960usize, 480usize);
        let mut pixels = vec![240u8; w * h];
        // Draw vertical stroke bars inside Frame::region() (y = 160..320) touching
        // its top and bottom borders, with blank white outside the guide.
        for y in 160..320 {
            for x in [300, 301, 302, 420, 421, 422] {
                pixels[y * w + x] = 40;
            }
        }
        let frame = Frame::new(w as u32, h as u32, pixels).unwrap();
        assert_eq!(recognize(&frame, &AtomicBool::new(false)), Reading::Clipped);
    }

    #[test]
    fn expired_job_cannot_publish_a_late_success() {
        let mut job = Job::start(Arc::new(sheet::sample("000").unwrap()));
        job.started -= Duration::from_secs(9);
        assert_eq!(job.poll(), Some(Reading::Failed));
    }

    #[test]
    #[ignore = "diagnostic: set WB_OCR_PROBE_PGM to a PGM/JPEG frame to print its reading"]
    fn env_frame_probe() {
        let Ok(path) = std::env::var("WB_OCR_PROBE_PGM") else {
            eprintln!("WB_OCR_PROBE_PGM not set; diagnostic probe skipped");
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let frame = crate::input_file::frame_from_bytes(&bytes).unwrap();
        println!(
            "probe reading: {:?}",
            recognize(&frame, &AtomicBool::new(false))
        );
    }

    #[test]
    #[ignore = "requires the local Tesseract executable with English language data"]
    fn real_tesseract_preserves_zeros() {
        let sample = sheet::sample("0012345678").unwrap();
        let region = sample.region();
        let reading = tesseract(
            sample.gray_region(),
            region.width,
            region.height,
            &AtomicBool::new(false),
        );
        assert!(
            matches!(&reading, Reading::Agreed(n)|Reading::Uncertain(n) if n.as_str()=="0012345678"),
            "{reading:?}"
        );
    }
}
