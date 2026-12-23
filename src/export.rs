//! Barcode label export: SVG (vector, for print), PGM and PNG (raster).
//!
//! Everything here is `std`-only. PNG support does **not** come from the
//! `image` crate: `Cargo.toml` enables only its `jpeg` feature, so no PNG
//! encoder is available without changing `Cargo.toml` (out of scope).
//! Instead, [`to_png`] is a minimal, self-contained PNG writer (8-bit
//! grayscale, zlib stored blocks, own CRC-32/Adler-32), verified by tests
//! that parse the produced chunks back.
//!
//! Raster rendering never resamples: a module is always a whole number of
//! pixels, at least [`MIN_PX_PER_MODULE`]. If the requested physical width
//! cannot provide that, [`px_per_module`] returns
//! [`ExportError::TooNarrow`] instead of clipping or scaling bars.
//!
//! Printing note: egui has no print pipeline. The intended flow is to save
//! a file with the `save_*` helpers and open it with the OS default viewer,
//! which owns printing. SVG carries real millimetre dimensions, so it
//! prints at exact size from any browser/viewer.

use std::fmt;
use std::path::Path;

/// Smallest legible raster module width. Below this a barcode risks
/// merging adjacent bars once printed or displayed.
pub const MIN_PX_PER_MODULE: u32 = 2;

/// Millimetres per inch, for mm <-> pixel conversions at a given DPI.
const MM_PER_INCH: f64 = 25.4;

#[derive(Debug)]
pub enum ExportError {
    /// The target width at the given DPI yields fewer than
    /// [`MIN_PX_PER_MODULE`] whole pixels per module.
    TooNarrow {
        modules: usize,
        available_px: u32,
        required_px: u32,
    },
    /// A non-positive, non-finite, or empty geometry input.
    InvalidInput(&'static str),
    /// Underlying filesystem failure from a `save_*` helper.
    Io(std::io::Error),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooNarrow {
                modules,
                available_px,
                required_px,
            } => write!(
                f,
                "target width is too narrow: {modules} modules need at least \
                 {required_px} px ({MIN_PX_PER_MODULE} px/module), only \
                 {available_px} px available"
            ),
            Self::InvalidInput(what) => write!(f, "invalid export input: {what}"),
            Self::Io(error) => write!(f, "could not write export file: {error}"),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ExportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Physical label size for [`to_svg`] and whether the human-readable
/// `label` text is drawn under the bars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgOptions {
    pub width_mm: f32,
    pub height_mm: f32,
    pub show_label: bool,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            width_mm: 50.0,
            height_mm: 20.0,
            show_label: true,
        }
    }
}

/// Format a finite millimetre value with at most 3 decimals, no trailing
/// zeros (`70`, `12.5`, `0.333`). Non-finite input becomes `0`.
fn fmt_mm(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let rounded = (f64::from(value) * 1000.0).round() / 1000.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        let text = format!("{rounded:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Escape text for XML content/attributes. Also replaces XML-1.0-forbidden
/// control characters with U+FFFD so the SVG stays well-formed.
fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

/// Render `modules` (`true` = black, quiet zones already included by the
/// caller, e.g. `Barcode::modules()`) as a standalone SVG document.
///
/// The `viewBox` is in millimetres and the root carries matching
/// `width`/`height` in `mm`, so the file prints at the exact requested
/// size. All black runs are merged into a single `<path>`. When
/// `opts.show_label` is set and `label` is non-empty, the label is drawn
/// centred under the bars, XML-escaped.
///
/// Non-positive or non-finite dimensions fall back to
/// [`SvgOptions::default`] values; an empty `modules` slice yields a
/// blank label. This function never fails.
pub fn to_svg(modules: &[bool], label: &str, opts: SvgOptions) -> String {
    let defaults = SvgOptions::default();
    let width_mm = if opts.width_mm.is_finite() && opts.width_mm > 0.0 {
        opts.width_mm
    } else {
        defaults.width_mm
    };
    let height_mm = if opts.height_mm.is_finite() && opts.height_mm > 0.0 {
        opts.height_mm
    } else {
        defaults.height_mm
    };

    let with_text = opts.show_label && !label.is_empty();
    let bar_height = if with_text {
        height_mm * 0.78
    } else {
        height_mm
    };

    let mut svg = String::with_capacity(512 + modules.len() * 8);
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}mm\" height=\"{}mm\" \
         viewBox=\"0 0 {} {}\">\n",
        fmt_mm(width_mm),
        fmt_mm(height_mm),
        fmt_mm(width_mm),
        fmt_mm(height_mm),
    ));
    svg.push_str(&format!(
        "<rect width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>\n",
        fmt_mm(width_mm),
        fmt_mm(height_mm),
    ));

    if !modules.is_empty() {
        let module_mm = width_mm / modules.len() as f32;
        let mut path = String::new();
        let mut index = 0;
        while index < modules.len() {
            if !modules[index] {
                index += 1;
                continue;
            }
            let start = index;
            while index < modules.len() && modules[index] {
                index += 1;
            }
            let x = start as f32 * module_mm;
            let w = (index - start) as f32 * module_mm;
            path.push_str(&format!(
                "M{} 0h{}v{}h-{}Z",
                fmt_mm(x),
                fmt_mm(w),
                fmt_mm(bar_height),
                fmt_mm(w),
            ));
        }
        if !path.is_empty() {
            svg.push_str(&format!("<path d=\"{path}\" fill=\"#000000\"/>\n"));
        }
    }

    if with_text {
        svg.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" \
             font-family=\"monospace\" font-size=\"{}\" fill=\"#000000\">{}</text>\n",
            fmt_mm(width_mm / 2.0),
            fmt_mm(height_mm * 0.97),
            fmt_mm(height_mm * 0.16),
            escape_xml(label),
        ));
    }
    svg.push_str("</svg>\n");
    svg
}

/// Whole pixels per module for a raster `width_mm` wide at `dpi`.
///
/// Returns the largest integer `>= `[`MIN_PX_PER_MODULE`] that fits
/// `module_count` modules into the target width. The rendered raster is
/// then `module_count * result` px wide (see [`width_px`]), which may be
/// slightly narrower than the target — modules are never resampled or
/// clipped to fill it.
pub fn px_per_module(module_count: usize, width_mm: f32, dpi: f32) -> Result<u32, ExportError> {
    if module_count == 0 {
        return Err(ExportError::InvalidInput("module count is zero"));
    }
    if !width_mm.is_finite() || width_mm <= 0.0 {
        return Err(ExportError::InvalidInput("width_mm must be positive"));
    }
    if !dpi.is_finite() || dpi <= 0.0 {
        return Err(ExportError::InvalidInput("dpi must be positive"));
    }
    // The 1e-4 px epsilon absorbs binary representation error at exact
    // boundaries (e.g. 28 mm at 127 dpi is exactly 140 px mathematically).
    let target_px = (f64::from(width_mm) / MM_PER_INCH * f64::from(dpi) + 1e-4).floor();
    let available_px = target_px.clamp(0.0, f64::from(u32::MAX)) as u32;
    let required_px = (module_count as u32).saturating_mul(MIN_PX_PER_MODULE);
    let per_module = available_px / module_count as u32;
    if per_module < MIN_PX_PER_MODULE {
        return Err(ExportError::TooNarrow {
            modules: module_count,
            available_px,
            required_px,
        });
    }
    Ok(per_module)
}

/// Exact raster width in pixels for `module_count` modules at
/// `px_per_module` whole pixels each.
pub fn width_px(module_count: usize, px_per_module: u32) -> u32 {
    (module_count as u32).saturating_mul(px_per_module)
}

/// One grayscale scanline (black module = 0, white = 255), each module
/// widened to `px_per_module` whole pixels.
fn gray_row(modules: &[bool], px_per_module: u32) -> Vec<u8> {
    let per = px_per_module.max(1) as usize;
    let mut row = Vec::with_capacity(modules.len() * per);
    for &black in modules {
        row.extend(std::iter::repeat_n(if black { 0 } else { 255 }, per));
    }
    row
}

/// Render `modules` as a binary PGM (`P5`, maxval 255). Always available
/// with `std` only.
///
/// `px_per_module` and `height_px` must be at least 1 (values of 0 are
/// clamped to 1); obtain `px_per_module` from [`px_per_module`] so the
/// `>= `[`MIN_PX_PER_MODULE`] rule is enforced with a typed error.
pub fn to_pgm(modules: &[bool], px_per_module: u32, height_px: u32) -> Vec<u8> {
    let row = gray_row(modules, px_per_module);
    let height = height_px.max(1);
    let mut out = format!("P5\n{} {}\n255\n", row.len(), height).into_bytes();
    out.reserve(row.len() * height as usize);
    for _ in 0..height {
        out.extend_from_slice(&row);
    }
    out
}

/// CRC-32 (IEEE 802.3, reflected, polynomial 0xEDB88320) as used by PNG.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Adler-32 checksum as used by the zlib wrapper around DEFLATE data.
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

/// Append one PNG chunk: length, type, data, CRC-32 of type+data.
fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// Wrap `raw` scanlines in a zlib stream of DEFLATE *stored* (uncompressed)
/// blocks: header `0x78 0x01`, blocks of at most 65535 bytes, Adler-32
/// trailer. Valid per RFC 1950/1951 and decodable by every PNG reader.
fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    }
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(block) = chunks.next() {
        let last = chunks.peek().is_none();
        out.push(u8::from(last)); // BFINAL in bit 0, BTYPE=00, byte-aligned
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

/// Render `modules` as an 8-bit grayscale PNG using the minimal built-in
/// encoder (stored blocks, no compression). Same geometry contract as
/// [`to_pgm`]. The file is larger than a compressed PNG but fully valid;
/// barcode labels are small, so this is not a practical concern.
pub fn to_png(modules: &[bool], px_per_module: u32, height_px: u32) -> Vec<u8> {
    let row = gray_row(modules, px_per_module);
    let height = height_px.max(1);
    let width = row.len() as u32;

    let mut raw = Vec::with_capacity((row.len() + 1) * height as usize);
    for _ in 0..height {
        raw.push(0); // filter type: None
        raw.extend_from_slice(&row);
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale, no interlace

    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// Save [`to_svg`] output to `path`, overwriting any existing file.
pub fn save_svg(
    path: impl AsRef<Path>,
    modules: &[bool],
    label: &str,
    opts: SvgOptions,
) -> Result<(), ExportError> {
    std::fs::write(path, to_svg(modules, label, opts))?;
    Ok(())
}

/// Save [`to_pgm`] output to `path`, overwriting any existing file.
pub fn save_pgm(
    path: impl AsRef<Path>,
    modules: &[bool],
    px_per_module: u32,
    height_px: u32,
) -> Result<(), ExportError> {
    std::fs::write(path, to_pgm(modules, px_per_module, height_px))?;
    Ok(())
}

/// Save [`to_png`] output to `path`, overwriting any existing file.
pub fn save_png(
    path: impl AsRef<Path>,
    modules: &[bool],
    px_per_module: u32,
    height_px: u32,
) -> Result<(), ExportError> {
    std::fs::write(path, to_png(modules, px_per_module, height_px))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barcode::Barcode;
    use crate::number::Digits;

    fn black_runs(modules: &[bool]) -> usize {
        let mut runs = 0;
        let mut in_run = false;
        for &black in modules {
            if black && !in_run {
                runs += 1;
            }
            in_run = black;
        }
        runs
    }

    #[test]
    fn svg_of_real_zero_zero_has_quiet_zones_and_coherent_counts() {
        let code = Barcode::new(Digits::parse("00").unwrap());
        let modules = code.modules();
        // Start C + value 0 + checksum + stop, plus two 12-module quiet zones.
        assert_eq!(modules.len(), 12 + 11 + 11 + 11 + 13 + 12);
        assert!(modules[..12].iter().all(|&m| !m));
        assert!(modules[modules.len() - 12..].iter().all(|&m| !m));

        // 70 mm wide => exactly 1 mm per module, so coordinates are integers
        // and the first bar must start at x=12 (the left quiet zone).
        let svg = to_svg(
            modules,
            "00",
            SvgOptions {
                width_mm: 70.0,
                height_mm: 20.0,
                show_label: true,
            },
        );
        assert!(svg.contains("width=\"70mm\""), "{svg}");
        assert!(svg.contains("height=\"20mm\""), "{svg}");
        assert!(svg.contains("viewBox=\"0 0 70 20\""), "{svg}");
        assert_eq!(svg.matches("<path").count(), 1, "{svg}");
        assert_eq!(
            svg.matches('M').count(),
            black_runs(modules),
            "one path segment per black run: {svg}"
        );
        assert!(svg.contains("M12 0"), "first bar after quiet zone: {svg}");
        // Last black module ends at 70 - 12 = 58, i.e. no segment starts
        // at or beyond x=58.
        assert!(!svg.contains("M58 "), "{svg}");
        assert!(svg.contains(">00</text>"), "{svg}");
    }

    #[test]
    fn svg_escapes_label_xml() {
        let svg = to_svg(&[true, false, true], "<a&\"b'>", SvgOptions::default());
        assert!(svg.contains("&lt;a&amp;&quot;b&apos;&gt;"), "{svg}");
        assert!(!svg.contains("<a&"), "{svg}");
    }

    #[test]
    fn svg_without_label_has_no_text_and_full_height_bars() {
        let svg = to_svg(
            &[true],
            "hidden",
            SvgOptions {
                width_mm: 10.0,
                height_mm: 10.0,
                show_label: false,
            },
        );
        assert!(!svg.contains("<text"), "{svg}");
        assert!(svg.contains("v10"), "bars span full height: {svg}");
    }

    #[test]
    fn px_per_module_exact_boundaries_and_too_narrow() {
        // 127 dpi = 5 px/mm exactly. 70 modules need >= 140 px for 2 px each.
        assert_eq!(px_per_module(70, 28.0, 127.0).unwrap(), 2);
        assert_eq!(px_per_module(70, 42.0, 127.0).unwrap(), 3);
        // 41.9 mm = 209 px -> still 2 whole px/module, never resampled up.
        assert_eq!(px_per_module(70, 41.9, 127.0).unwrap(), 2);
        assert_eq!(width_px(70, 2), 140);

        // 27.9 mm = 139 px -> 1 px/module would be required: typed error.
        match px_per_module(70, 27.9, 127.0) {
            Err(ExportError::TooNarrow {
                modules,
                available_px,
                required_px,
            }) => {
                assert_eq!(modules, 70);
                assert_eq!(available_px, 139);
                assert_eq!(required_px, 140);
            }
            other => panic!("expected TooNarrow, got {other:?}"),
        }

        assert!(matches!(
            px_per_module(0, 28.0, 127.0),
            Err(ExportError::InvalidInput(_))
        ));
        assert!(matches!(
            px_per_module(70, 0.0, 127.0),
            Err(ExportError::InvalidInput(_))
        ));
        assert!(matches!(
            px_per_module(70, 28.0, f32::NAN),
            Err(ExportError::InvalidInput(_))
        ));
    }

    #[test]
    fn pgm_header_and_exact_size_and_pixels() {
        let pgm = to_pgm(&[false, true, true, false], 2, 3);
        let header = b"P5\n8 3\n255\n";
        assert_eq!(&pgm[..header.len()], header);
        assert_eq!(pgm.len(), header.len() + 8 * 3);
        let expected_row = [255, 255, 0, 0, 0, 0, 255, 255];
        for row in 0..3 {
            let start = header.len() + row * 8;
            assert_eq!(&pgm[start..start + 8], expected_row);
        }
    }

    #[test]
    fn crc32_known_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        // The well-known CRC stored in every PNG IEND chunk.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    /// Parse our PNG back: verify signature, per-chunk CRCs, IHDR, and
    /// inflate the zlib stored blocks by hand to recover the scanlines.
    #[test]
    fn png_round_trip_through_own_parser() {
        let modules = [false, true, true, false, true];
        let png = to_png(&modules, 3, 2);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

        let (mut ihdr, mut idat, mut saw_iend) = (None, Vec::new(), false);
        let mut pos = 8;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let stored_crc =
                u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            assert_eq!(
                stored_crc,
                crc32(&png[pos + 4..pos + 8 + len]),
                "CRC of chunk {}",
                String::from_utf8_lossy(kind)
            );
            match kind {
                b"IHDR" => ihdr = Some(data.to_vec()),
                b"IDAT" => idat.extend_from_slice(data),
                b"IEND" => saw_iend = true,
                other => panic!("unexpected chunk {}", String::from_utf8_lossy(other)),
            }
            pos += 12 + len;
        }
        assert_eq!(pos, png.len());
        assert!(saw_iend);

        let ihdr = ihdr.expect("IHDR present");
        assert_eq!(u32::from_be_bytes(ihdr[0..4].try_into().unwrap()), 15);
        assert_eq!(u32::from_be_bytes(ihdr[4..8].try_into().unwrap()), 2);
        assert_eq!(&ihdr[8..13], &[8, 0, 0, 0, 0]);

        // zlib header must satisfy the FCHECK divisibility rule.
        assert_eq!((u16::from(idat[0]) << 8 | u16::from(idat[1])) % 31, 0);
        let mut raw = Vec::new();
        let mut p = 2;
        loop {
            let last = idat[p] & 1 == 1;
            let len = u16::from_le_bytes(idat[p + 1..p + 3].try_into().unwrap());
            let nlen = u16::from_le_bytes(idat[p + 3..p + 5].try_into().unwrap());
            assert_eq!(nlen, !len);
            raw.extend_from_slice(&idat[p + 5..p + 5 + len as usize]);
            p += 5 + len as usize;
            if last {
                break;
            }
        }
        let adler = u32::from_be_bytes(idat[p..p + 4].try_into().unwrap());
        assert_eq!(adler, adler32(&raw));
        assert_eq!(p + 4, idat.len());

        // Two scanlines: filter byte 0, then W B B W B at 3 px per module.
        let expected_row: [u8; 16] = [0, 255, 255, 255, 0, 0, 0, 0, 0, 0, 255, 255, 255, 0, 0, 0];
        assert_eq!(raw.len(), 32);
        assert_eq!(&raw[..16], expected_row);
        assert_eq!(&raw[16..], expected_row);
    }

    #[test]
    fn save_helpers_write_and_wrap_io_errors() {
        let dir =
            std::env::temp_dir().join(format!("webcam-barcode-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let svg_path = dir.join("label.svg");
        save_svg(&svg_path, &[true, false], "7", SvgOptions::default()).unwrap();
        let written = std::fs::read_to_string(&svg_path).unwrap();
        assert!(written.contains("<svg"));
        assert!(written.contains(">7</text>"));

        let pgm_path = dir.join("label.pgm");
        save_pgm(&pgm_path, &[true], 2, 4).unwrap();
        assert_eq!(std::fs::read(&pgm_path).unwrap(), to_pgm(&[true], 2, 4));

        let png_path = dir.join("label.png");
        save_png(&png_path, &[true], 2, 4).unwrap();
        assert_eq!(std::fs::read(&png_path).unwrap(), to_png(&[true], 2, 4));

        let missing = dir.join("no-such-dir").join("x.svg");
        assert!(matches!(
            save_svg(&missing, &[true], "7", SvgOptions::default()),
            Err(ExportError::Io(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
