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

fn tesseract(gray: Vec<u8>, w: u32, h: u32, cancelled: &AtomicBool) -> Reading {
    let Some(path) = executable() else {
        return Reading::Unavailable;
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
            "7",
            "-l",
            "eng",
            "-c",
            "tessedit_create_tsv=1",
        ]);
    let Ok(mut child) = Managed::spawn(&mut command) else {
        return Reading::Unavailable;
    };
    let (Some(mut input), Some(mut output)) = (child.0.stdin.take(), child.0.stdout.take()) else {
        return Reading::Failed;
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
        return Reading::Failed;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && !cancelled.load(Ordering::Acquire) {
        match child.0.try_wait() {
            Ok(Some(status)) if status.success() => {
                return receive
                    .recv_timeout(Duration::from_secs(1))
                    .map_or(Reading::Failed, |data| parse_tsv(&data));
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            _ => return Reading::Failed,
        }
    }
    Reading::Failed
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

fn recognize(frame: &Frame, cancelled: &AtomicBool) -> Reading {
    let region = frame.region();
    let gray = frame.gray_region();
    let Some(cutoff) = threshold(&gray) else {
        return Reading::Empty;
    };
    let binary: Vec<_> = gray
        .iter()
        .map(|&p| if p <= cutoff { 0 } else { 255 })
        .collect();
    let shapes = glyph::recognize(&binary, region.width);
    if cancelled.load(Ordering::Acquire) {
        return Reading::Failed;
    }
    compare(
        tesseract(gray, region.width, region.height, cancelled),
        shapes,
    )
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
    fn expired_job_cannot_publish_a_late_success() {
        let mut job = Job::start(Arc::new(sheet::sample("000").unwrap()));
        job.started -= Duration::from_secs(9);
        assert_eq!(job.poll(), Some(Reading::Failed));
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
