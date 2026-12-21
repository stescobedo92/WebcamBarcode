//! Conservative second reader for dark, printed digits on light paper.
//! Every foreground component must fit the same line and a digit template.
//! Matching is independent of the text produced by Tesseract.
use crate::{
    number::{Digits, MAX_DIGITS},
    sheet::{self, HACK_REGULAR, UBUNTU_LIGHT},
};
use std::sync::OnceLock;

const ROWS: usize = 32;
const COLS: usize = 24;

struct Glyph {
    bits: [u32; ROWS],
    aspect: f32,
}

impl Glyph {
    fn distance(&self, other: &Self) -> f32 {
        let mut union = 0;
        let mut difference = 0;
        for (&a, &b) in self.bits.iter().zip(&other.bits) {
            union += (a | b).count_ones();
            difference += (a ^ b).count_ones();
        }
        difference as f32 / union.max(1) as f32 + 0.4 * (self.aspect - other.aspect).abs()
    }
}

fn segment(pixels: &[u8], width: usize) -> Option<Vec<Glyph>> {
    if width == 0 || !pixels.len().is_multiple_of(width) {
        return None;
    }
    let height = pixels.len() / width;
    let ink = |x: usize, y: usize| pixels[y * width + x] < 128;
    let mut spans = Vec::new();
    let mut x = 0;
    let blank = |x| (0..height).all(|y| !ink(x, y));
    while x < width {
        if blank(x) {
            x += 1;
            continue;
        }
        let left = x;
        while x < width && !blank(x) {
            x += 1;
        }
        if spans.len() == MAX_DIGITS || left == 0 || x == width {
            return None;
        }
        let occupied = |&y: &usize| (left..x).any(|col| ink(col, y));
        let top = (0..height).find(occupied)?;
        let bottom = (top..height).rfind(occupied)? + 1;
        if top == 0 || bottom == height || bottom - top < 14 {
            return None;
        }
        spans.push((left, top, x - left, bottom - top));
    }

    let line_height = spans.iter().map(|span| span.3).max()?;
    let first_top = spans[0].1;
    let mut last = spans[0].0;
    let mut result = Vec::with_capacity(spans.len());
    for (left, top, w, h) in spans {
        let aspect = w as f32 / h as f32;
        if !(0.12..=1.05).contains(&aspect)
            || top.abs_diff(first_top) > line_height / 4
            || h * 4 < line_height * 3
            || left - last > line_height / 2
        {
            return None;
        }
        last = left + w;
        let mut bits = [0; ROWS];
        for (row, mask) in bits.iter_mut().enumerate() {
            let y = top + (2 * row + 1) * h / (2 * ROWS);
            for col in 0..COLS {
                let x = left + (2 * col + 1) * w / (2 * COLS);
                *mask = (*mask << 1) | u32::from(ink(x, y));
            }
        }
        result.push(Glyph { bits, aspect });
    }
    Some(result)
}

fn templates() -> &'static [[Glyph; 10]] {
    static FONTS: OnceLock<Vec<[Glyph; 10]>> = OnceLock::new();
    FONTS.get_or_init(|| {
        [UBUNTU_LIGHT, HACK_REGULAR]
            .into_iter()
            .filter_map(|face| {
                let sheet = sheet::render("0123456789", face, 106.)?;
                segment(&sheet.gray_region(), sheet.region().width as usize)?
                    .try_into()
                    .ok()
            })
            .collect()
    })
}

pub fn recognize(pixels: &[u8], width: u32) -> Option<Digits> {
    let shapes = segment(pixels, width as usize)?;
    let mut text = String::with_capacity(shapes.len());
    for glyph in shapes {
        let mut scores = [f32::INFINITY; 10];
        for font in templates() {
            for (score, reference) in scores.iter_mut().zip(font) {
                *score = score.min(glyph.distance(reference));
            }
        }
        let (digit, &best) = scores
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))?;
        // Reject weak matches and near ties, including 3/8 and 6/8.
        if best > 0.30 || scores.iter().filter(|&&score| score < best + 0.075).count() != 1 {
            return None;
        }
        text.push(char::from(b'0' + digit as u8));
    }
    Digits::parse(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_blank_clipped_or_unrelated_components() {
        assert!(segment(&[255; 400], 20).is_none());
        assert!(segment(&[0; 400], 20).is_none());
        let mut page = [255; 1600];
        for y in 5..23 {
            page[40 * y + 2..40 * y + 10].fill(0);
        }
        page[40 * 30 + 32] = 0;
        assert!(segment(&page, 40).is_none());
    }

    #[test]
    fn local_templates_read_separate_printed_digits() {
        for (face, size, text) in [
            (UBUNTU_LIGHT, 86., "0012345678"),
            (HACK_REGULAR, 92., "9876543210"),
            (UBUNTU_LIGHT, 102., "7"),
        ] {
            let frame = sheet::render(text, face, size).unwrap();
            let digits = recognize(&frame.gray_region(), frame.region().width).unwrap();
            assert_eq!(digits.as_str(), text);
        }
    }
}
