//! Loading still images from files into validated [`Frame`]s.
//!
//! Format detection uses magic bytes only; the file extension is never
//! trusted, because it can lie.
//!
//! | Format | Magic | Supported |
//! |--------|-------|-----------|
//! | JPEG | `FF D8` | yes, via the `image` crate (its only enabled codec) |
//! | PGM P5 (binary) | `P5` | yes, strict parser, `maxval` 255 only |
//! | PGM P2 (ASCII) | `P2` | yes, strict parser, `maxval` 255 only |
//! | PNG | `89 50 4E 47` | **no** — named gap: PNG needs DEFLATE, and the
//!   `image` crate is built here with only the `jpeg` feature. PNG input is
//!   rejected with [`InputError::UnsupportedFormat`]; no partial PNG decoder
//!   is attempted. Supporting PNG means enabling the `png` feature (or
//!   another decoder crate), which is out of scope for this module. |
//! | other Netpbm (`P1`/`P3`/`P4`/`P6`/`P7`) | `P` + digit | no |
//! | anything else | — | no |
//!
//! The PGM parser follows the Netpbm PGM specification
//! (<https://netpbm.sourceforge.net/doc/pgm.html>): the header is the magic
//! number followed by ASCII-decimal width, height, and maxval, separated by
//! whitespace, with `#`-to-end-of-line comments allowed wherever header
//! whitespace may appear. For P5 a single whitespace character separates
//! maxval from the binary raster (a CR LF pair counts as that one line
//! ending). This implementation is deliberately stricter than the spec in
//! two places and never "repairs" input: `maxval` must be exactly 255
//! (16-bit and scaled samples are rejected, not rescaled), dimensions must
//! fit [`Frame`] (64..=1920 x 48..=1080), and the raster must contain
//! exactly `width * height` samples — neither truncated nor padded.
//!
//! Integration notes for the UI layer:
//! - egui reports dropped files as `PathBuf`s (and, on some platforms,
//!   in-memory bytes). Drop paths go to [`load_frame`]; dropped bytes, when
//!   they have no path, go to [`frame_from_bytes`]. The dropped name or
//!   extension must not be used to pick a decoder.
//! - `.csv` / `.txt` drops are **not** images and must not come here; they
//!   belong to the batch list handling (`batch.rs`). Routing is the
//!   caller's job: send a path here only when the user asked to load an
//!   image. Sending a CSV here yields `UnsupportedFormat`, by design.
//! - Pasting an image from the clipboard is a named gap: egui exposes only
//!   text clipboard input, so there is no image-paste path without extra
//!   platform code. If one is ever added, the clipboard bytes would enter
//!   through [`frame_from_bytes`] unchanged.

use crate::frame::Frame;
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use std::fmt;
use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::Path;

/// Maximum accepted input size: 16 MiB.
///
/// The largest valid [`Frame`] is 1920x1080 = 2,073,600 gray samples, so a
/// P5 raster tops out near 2 MiB and a P2 raster — at most four characters
/// per sample (`"255 "`) — near 8.3 MiB. 16 MiB therefore covers every PGM
/// that can possibly become a `Frame`, with generous headroom for a
/// full-resolution JPEG, while still bounding memory before any decoder
/// runs. Files are read through a `Take(MAX_FILE_BYTES + 1)` limit, so an
/// oversized file is never loaded unbounded.
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Errors from [`load_frame`] and [`frame_from_bytes`].
#[derive(Debug, PartialEq, Eq)]
pub enum InputError {
    /// The file could not be read (missing, permission denied, ...). Only
    /// the [`io::ErrorKind`] is kept so the error stays comparable and the
    /// caller can still distinguish "not found" from real failures.
    Io(io::ErrorKind),
    /// The format is recognized (or unrecognizable) but not decodable
    /// here. The message is user-facing: it names the format and what to
    /// do instead.
    UnsupportedFormat(&'static str),
    /// The input exceeds the given byte limit ([`MAX_FILE_BYTES`] through
    /// the public entry points).
    TooLarge { limit: usize },
    /// The image dimensions fall outside the [`Frame`] range
    /// (64..=1920 x 48..=1080).
    BadDimensions { width: u32, height: u32 },
    /// The input claims a supported format but is malformed. The message
    /// says what is wrong; malformed input is never repaired.
    Corrupt(&'static str),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "could not read the image file ({kind})"),
            Self::UnsupportedFormat(msg) => write!(f, "unsupported image format: {msg}"),
            Self::TooLarge { limit } => {
                write!(
                    f,
                    "image file is larger than the {} MiB limit",
                    limit / (1024 * 1024)
                )
            }
            Self::BadDimensions { width, height } => write!(
                f,
                "image size {width}x{height} is outside the supported range 64x48 to 1920x1080"
            ),
            Self::Corrupt(msg) => write!(f, "corrupt image file: {msg}"),
        }
    }
}

impl std::error::Error for InputError {}

impl From<io::Error> for InputError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Load an image file at `path` and convert it to a grayscale [`Frame`].
///
/// The format is detected from the file's magic bytes, not its extension,
/// so a PGM saved as `scan.png` still loads and a PNG saved as `scan.jpg`
/// still reports [`InputError::UnsupportedFormat`]. At most
/// [`MAX_FILE_BYTES`] + 1 bytes are read from disk.
pub fn load_frame(path: &Path) -> Result<Frame, InputError> {
    let bytes = read_limited(path, MAX_FILE_BYTES)?;
    frame_from_bytes(&bytes)
}

/// Convert encoded image `bytes` (already in memory, e.g. dropped-file
/// bytes without a path) to a grayscale [`Frame`].
///
/// Detection is by magic bytes, so no format or extension hint is taken:
/// a hint could only contradict the bytes, and the bytes win.
pub fn frame_from_bytes(bytes: &[u8]) -> Result<Frame, InputError> {
    frame_from_bytes_limited(bytes, MAX_FILE_BYTES)
}

/// [`frame_from_bytes`] with an injectable size limit, so the size check
/// itself is testable without allocating [`MAX_FILE_BYTES`].
fn frame_from_bytes_limited(bytes: &[u8], limit: usize) -> Result<Frame, InputError> {
    if bytes.len() > limit {
        return Err(InputError::TooLarge { limit });
    }
    if bytes.is_empty() {
        return Err(InputError::Corrupt("the file is empty"));
    }
    // Magic bytes decide; never the extension. JPEG starts with the SOI
    // marker FF D8, PNG with 89 50 4E 47 ("‰PNG"), PGM with ASCII P5/P2.
    if bytes.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(bytes)
    } else if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Err(InputError::UnsupportedFormat(
            "PNG images cannot be decoded yet; convert the image to JPEG or PGM (P5/P2) first",
        ))
    } else if bytes.starts_with(b"P5") {
        decode_pgm(bytes, PgmKind::Binary)
    } else if bytes.starts_with(b"P2") {
        decode_pgm(bytes, PgmKind::Ascii)
    } else if bytes.len() >= 2 && bytes[0] == b'P' && bytes[1].is_ascii_digit() {
        Err(InputError::UnsupportedFormat(
            "only the PGM P5/P2 variants of Netpbm are supported",
        ))
    } else {
        Err(InputError::UnsupportedFormat(
            "unrecognized file; supported image formats are JPEG and PGM (P5/P2)",
        ))
    }
}

/// Read at most `limit + 1` bytes from `path`; anything longer is
/// [`InputError::TooLarge`] without loading the rest of the file.
fn read_limited(path: &Path, limit: usize) -> Result<Vec<u8>, InputError> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(InputError::TooLarge { limit });
    }
    Ok(bytes)
}

fn decode_jpeg(bytes: &[u8]) -> Result<Frame, InputError> {
    // Read the header first so out-of-range dimensions are reported as
    // such (and rejected before decoding allocates anything), instead of
    // surfacing as a generic decoder failure.
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
        .into_dimensions()
        .map_err(|_| InputError::Corrupt("the JPEG header could not be read"))?;
    if Frame::byte_len(width, height).is_none() {
        return Err(InputError::BadDimensions { width, height });
    }
    // Same defensive limits as the camera MJPEG path in frame.rs.
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|_| InputError::Corrupt("the JPEG data could not be decoded"))?;
    if decoded.dimensions() != (width, height) {
        return Err(InputError::Corrupt(
            "the JPEG dimensions changed while decoding",
        ));
    }
    Frame::new(width, height, decoded.into_luma8().into_raw())
        .ok_or(InputError::BadDimensions { width, height })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PgmKind {
    /// `P5`: binary raster.
    Binary,
    /// `P2`: ASCII-decimal raster.
    Ascii,
}

/// Byte cursor over a PGM file. Header tokens are ASCII decimal separated
/// by whitespace and `#` comments, per the Netpbm PGM specification.
struct PgmCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> PgmCursor<'a> {
    /// Skip whitespace and `#`-to-end-of-line comments. Comments may
    /// appear anywhere header whitespace may appear.
    fn skip_separators(&mut self) {
        loop {
            while self
                .bytes
                .get(self.pos)
                .is_some_and(u8::is_ascii_whitespace)
            {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) != Some(&b'#') {
                return;
            }
            while !matches!(self.bytes.get(self.pos), None | Some(b'\n' | b'\r')) {
                self.pos += 1;
            }
        }
    }

    /// Next token: a run of bytes up to the next whitespace or `#`.
    fn next_token(&mut self) -> Option<&'a [u8]> {
        self.skip_separators();
        let start = self.pos;
        while let Some(&byte) = self.bytes.get(self.pos) {
            if byte.is_ascii_whitespace() || byte == b'#' {
                break;
            }
            self.pos += 1;
        }
        (self.pos > start).then(|| &self.bytes[start..self.pos])
    }

    /// Next token parsed as a strict ASCII-decimal `u32`: digits only, no
    /// sign, no empty token, no overflow.
    fn next_u32(&mut self, what: &'static str) -> Result<u32, InputError> {
        let token = self.next_token().ok_or(InputError::Corrupt(what))?;
        parse_pgm_u32(token).ok_or(InputError::Corrupt(what))
    }
}

fn parse_pgm_u32(token: &[u8]) -> Option<u32> {
    if token.is_empty() || !token.iter().all(u8::is_ascii_digit) {
        return None;
    }
    token.iter().try_fold(0u32, |acc, &digit| {
        acc.checked_mul(10)?.checked_add(u32::from(digit - b'0'))
    })
}

fn decode_pgm(bytes: &[u8], kind: PgmKind) -> Result<Frame, InputError> {
    let mut cursor = PgmCursor { bytes, pos: 2 };
    // The magic number must be followed by whitespace or a comment, so
    // e.g. "P52..." is not silently read as a P5 header.
    match bytes.get(2) {
        Some(&byte) if byte.is_ascii_whitespace() || byte == b'#' => {}
        _ => return Err(InputError::Corrupt("the PGM header is malformed")),
    }
    let width = cursor.next_u32("the PGM width is missing or not a decimal number")?;
    let height = cursor.next_u32("the PGM height is missing or not a decimal number")?;
    let maxval = cursor.next_u32("the PGM maxval is missing or not a decimal number")?;
    // Validated dimension range first: nothing is allocated for an image
    // that can never become a Frame.
    let len = Frame::byte_len(width, height).ok_or(InputError::BadDimensions { width, height })?;
    if maxval != 255 {
        return Err(InputError::UnsupportedFormat(
            "PGM files must use maxval 255 (8-bit samples); other maxval values are not rescaled",
        ));
    }
    let pixels = match kind {
        PgmKind::Binary => {
            // Exactly one whitespace character separates maxval from the
            // raster; a CR LF pair counts as that one line ending.
            // Comments are not allowed here.
            match bytes.get(cursor.pos) {
                Some(&byte) if byte.is_ascii_whitespace() => {
                    cursor.pos += 1;
                    if byte == b'\r' && bytes.get(cursor.pos) == Some(&b'\n') {
                        cursor.pos += 1;
                    }
                }
                _ => {
                    return Err(InputError::Corrupt(
                        "the PGM raster must start after a single whitespace",
                    ));
                }
            }
            let raster = &bytes[cursor.pos..];
            if raster.len() != len {
                return Err(InputError::Corrupt(
                    "the PGM raster does not contain exactly width*height bytes",
                ));
            }
            raster.to_owned()
        }
        PgmKind::Ascii => {
            let mut pixels = Vec::with_capacity(len);
            for _ in 0..len {
                let token = cursor
                    .next_token()
                    .ok_or(InputError::Corrupt("the PGM raster is truncated"))?;
                let value = parse_pgm_u32(token)
                    .ok_or(InputError::Corrupt("a PGM sample is not a decimal number"))?;
                if value > 255 {
                    return Err(InputError::Corrupt("a PGM sample exceeds maxval"));
                }
                pixels.push(value as u8);
            }
            if cursor.next_token().is_some() {
                return Err(InputError::Corrupt(
                    "the PGM raster has more than width*height samples",
                ));
            }
            pixels
        }
    };
    Frame::new(width, height, pixels).ok_or(InputError::BadDimensions { width, height })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 80x60 gradient-ish pattern, distinct enough that offset or stride
    /// bugs cannot hide.
    fn pattern(width: u32, height: u32) -> Vec<u8> {
        (0..width * height)
            .map(|i| ((i % width) * 3 + (i / width) * 5) as u8)
            .collect()
    }

    fn pgm_p5(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = format!("P5\n# a header comment\n{width} {height}\n255\n").into_bytes();
        bytes.extend_from_slice(pixels);
        bytes
    }

    fn pgm_p2(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut text = format!("P2 # comment after magic\n{width}\t{height} # dims\n255\n");
        for (i, value) in pixels.iter().enumerate() {
            // Irregular separators, plus a comment inside the raster.
            text.push_str(&value.to_string());
            text.push(if i % 7 == 6 { '\n' } else { ' ' });
            if i == 100 {
                text.push_str("# mid-raster comment\n");
            }
        }
        text.into_bytes()
    }

    fn jpeg(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(pixels, width, height, image::ExtendedColorType::L8)
            .unwrap();
        bytes
    }

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "webcam-barcode-input-file-{}-{name}",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn pgm_p5_and_p2_round_trip_exactly() {
        let pixels = pattern(80, 60);
        for bytes in [pgm_p5(80, 60, &pixels), pgm_p2(80, 60, &pixels)] {
            let frame = frame_from_bytes(&bytes).unwrap();
            assert_eq!((frame.width(), frame.height()), (80, 60));
            assert_eq!(frame.pixels(), pixels);
        }
    }

    #[test]
    fn pgm_p5_accepts_crlf_before_raster_but_no_comment() {
        let pixels = pattern(64, 48);
        let mut crlf = b"P5\r\n64 48\r\n255\r\n".to_vec();
        crlf.extend_from_slice(&pixels);
        assert_eq!(frame_from_bytes(&crlf).unwrap().pixels(), pixels);
        let mut commented = b"P5\n64 48\n255# nope\n".to_vec();
        commented.extend_from_slice(&pixels);
        assert!(matches!(
            frame_from_bytes(&commented),
            Err(InputError::Corrupt(_))
        ));
    }

    #[test]
    fn jpeg_round_trips_within_lossy_tolerance() {
        // A solid field survives JPEG's DCT almost exactly; per-pixel
        // gradients would not, so they are not used for value checks.
        let bytes = jpeg(80, 60, &[111; 80 * 60]);
        assert!(bytes.starts_with(&[0xFF, 0xD8]));
        let frame = frame_from_bytes(&bytes).unwrap();
        assert_eq!((frame.width(), frame.height()), (80, 60));
        assert!(
            frame.pixels().iter().all(|&p| (108..=114).contains(&p)),
            "solid 111 field decoded out of tolerance: {:?}",
            &frame.pixels()[..8]
        );
        // Two large blocks keep their order through the round trip.
        let mut blocks = vec![30; 80 * 60];
        blocks[80 * 30..].fill(220);
        let frame = frame_from_bytes(&jpeg(80, 60, &blocks)).unwrap();
        assert!(frame.pixels()[80 * 15] < 80, "top block");
        assert!(frame.pixels()[80 * 45] > 180, "bottom block");
    }

    #[test]
    fn png_is_an_explicit_named_gap() {
        let png = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        match frame_from_bytes(&png) {
            Err(InputError::UnsupportedFormat(msg)) => assert!(msg.contains("PNG"), "{msg}"),
            Err(InputError::Corrupt(msg)) => {
                panic!("expected UnsupportedFormat, got Corrupt: {msg}")
            }
            Err(other) => panic!("expected UnsupportedFormat, got {other}"),
            Ok(_) => panic!("expected UnsupportedFormat, got a decoded frame"),
        }
    }

    #[test]
    fn garbage_other_netpbm_and_empty_are_rejected() {
        assert!(matches!(
            frame_from_bytes(b"this is not an image at all"),
            Err(InputError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            frame_from_bytes(b"P6\n64 48\n255\n"),
            Err(InputError::UnsupportedFormat(_))
        ));
        assert!(matches!(frame_from_bytes(b""), Err(InputError::Corrupt(_))));
        // A CSV is not an image: it belongs to batch.rs, never here.
        assert!(matches!(
            frame_from_bytes(b"1234567890123,foo\n"),
            Err(InputError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn corrupt_supported_formats_are_rejected_not_repaired() {
        // Truncated and padded P5 rasters.
        let pixels = pattern(64, 48);
        let mut truncated = pgm_p5(64, 48, &pixels);
        truncated.pop();
        assert!(matches!(
            frame_from_bytes(&truncated),
            Err(InputError::Corrupt(_))
        ));
        let mut padded = pgm_p5(64, 48, &pixels);
        padded.push(0);
        assert!(matches!(
            frame_from_bytes(&padded),
            Err(InputError::Corrupt(_))
        ));
        // Truncated and over-long P2 rasters.
        assert!(matches!(
            frame_from_bytes(&pgm_p2(64, 48, &pixels[..100])),
            Err(InputError::Corrupt(_))
        ));
        let mut extra = pgm_p2(64, 48, &pixels);
        extra.extend_from_slice(b" 7");
        assert!(matches!(
            frame_from_bytes(&extra),
            Err(InputError::Corrupt(_))
        ));
        // Sample above maxval, non-decimal sample, missing header fields.
        assert!(matches!(
            frame_from_bytes(b"P2\n64 48\n255\n256"),
            Err(InputError::Corrupt(_))
        ));
        assert!(matches!(
            frame_from_bytes(b"P2\n64 48\n255\n1x"),
            Err(InputError::Corrupt(_))
        ));
        assert!(matches!(
            frame_from_bytes(b"P5\n64\n"),
            Err(InputError::Corrupt(_))
        ));
        // JPEG cut before its frame header, and garbage after the SOI
        // marker. (A scan cut mid-way is not used here: the underlying
        // decoder fills missing blocks instead of failing, so that case
        // is the decoder's documented leniency, not this module's call.)
        let full = jpeg(80, 60, &pattern(80, 60));
        assert!(matches!(
            frame_from_bytes(&full[..8]),
            Err(InputError::Corrupt(_))
        ));
        assert!(matches!(
            frame_from_bytes(&[0xFF, 0xD8, 0x00, 0x11, 0x22, 0x33]),
            Err(InputError::Corrupt(_))
        ));
    }

    #[test]
    fn non_255_maxval_is_rejected_without_rescaling() {
        let pixels = pattern(64, 48);
        let mut bytes = b"P5\n64 48\n100\n".to_vec();
        bytes.extend_from_slice(&pixels);
        assert!(matches!(
            frame_from_bytes(&bytes),
            Err(InputError::UnsupportedFormat(msg)) if msg.contains("255")
        ));
    }

    #[test]
    fn out_of_range_dimensions_are_rejected_before_decoding() {
        for (width, height) in [(63, 48), (64, 47), (1921, 48), (64, 1081), (0, 0)] {
            let bytes = format!("P5\n{width} {height}\n255\n").into_bytes();
            assert_eq!(
                frame_from_bytes(&bytes).err(),
                Some(InputError::BadDimensions { width, height }),
                "{width}x{height}"
            );
        }
        // JPEG below the minimum Frame size reports its real dimensions.
        assert_eq!(
            frame_from_bytes(&jpeg(32, 32, &[7; 32 * 32])).err(),
            Some(InputError::BadDimensions {
                width: 32,
                height: 32
            })
        );
        // The smallest valid size loads.
        assert!(frame_from_bytes(&pgm_p5(64, 48, &pattern(64, 48))).is_ok());
    }

    #[test]
    fn size_limit_is_enforced_without_allocating_the_full_limit() {
        // The injected-limit seams exercise the exact TooLarge path used
        // with MAX_FILE_BYTES, without creating a 16 MiB file or buffer.
        let pixels = pattern(64, 48);
        let bytes = pgm_p5(64, 48, &pixels);
        assert_eq!(
            frame_from_bytes_limited(&bytes, bytes.len() - 1).err(),
            Some(InputError::TooLarge {
                limit: bytes.len() - 1
            })
        );
        assert!(frame_from_bytes_limited(&bytes, bytes.len()).is_ok());
        // read_limited caps the read itself (Take(limit + 1)).
        let path = temp_file("limited.pgm", &bytes);
        assert_eq!(
            read_limited(&path, 8).err(),
            Some(InputError::TooLarge { limit: 8 })
        );
        assert_eq!(read_limited(&path, bytes.len()).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn load_frame_reads_from_disk_and_ignores_the_extension() {
        let pixels = pattern(80, 60);
        // A PGM under a .png name loads: magic bytes win over extension.
        let path = temp_file("lying-name.png", &pgm_p5(80, 60, &pixels));
        assert_eq!(load_frame(&path).unwrap().pixels(), pixels);
        std::fs::remove_file(&path).unwrap();
        // A missing file surfaces its io kind, not a format error.
        let missing = std::env::temp_dir().join("webcam-barcode-input-file-does-not-exist.jpg");
        assert_eq!(
            load_frame(&missing).err(),
            Some(InputError::Io(io::ErrorKind::NotFound))
        );
    }

    #[test]
    fn error_messages_are_user_facing() {
        assert!(
            InputError::TooLarge {
                limit: MAX_FILE_BYTES
            }
            .to_string()
            .contains("16 MiB")
        );
        assert!(
            InputError::BadDimensions {
                width: 4000,
                height: 3000
            }
            .to_string()
            .contains("4000x3000")
        );
    }
}
