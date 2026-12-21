use eframe::egui::{Rect, pos2, vec2};

pub const MINIMUM: [f32; 2] = [820., 600.];

pub struct Layout {
    pub capture: Rect,
    pub review: Rect,
    pub output: Rect,
    pub preview: Rect,
    pub field: Rect,
    pub hint: Rect,
    pub buttons: [Rect; 5],
    pub bars: Rect,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

impl Layout {
    pub fn new(screen: Rect) -> Self {
        let compact = screen.height() < 670.;
        let (edge, gap, top) = if compact {
            (16., 12., 70.)
        } else {
            (24., 18., 84.)
        };
        let bounds = screen.shrink2(vec2(edge, 0.));
        let first_y = bounds.top() + top;
        let bottom = bounds.bottom() - edge;
        let output_h = (screen.height() * 0.31)
            .round()
            .min(330.)
            .min(bottom - first_y - gap - 318.);
        let output = rect(bounds.left(), bottom - output_h, bounds.width(), output_h);
        let row_h = output.top() - gap - first_y;
        let right_w = ((bounds.width() - gap) * 0.42).round().clamp(330., 550.);
        let review = rect(bounds.right() - right_w, first_y, right_w, row_h);
        let capture = rect(
            bounds.left(),
            first_y,
            bounds.width() - gap - right_w,
            row_h,
        );
        let y = capture.bottom() - 62.;
        let preview = rect(
            capture.left() + 18.,
            first_y + 58.,
            capture.width() - 36.,
            y - first_y - 74.,
        );
        let field = rect(review.left() + 18., first_y + 91., right_w - 36., 54.);
        let hint = rect(
            field.left(),
            field.bottom() + 14.,
            field.width(),
            y - field.bottom() - 28.,
        );
        let btn = (preview.width() - 20.) / 3.;
        let a = rect(preview.left(), y, btn + 10., 44.);
        let b = rect(a.right() + 10., y, btn, 44.);
        let c = rect(b.right() + 10., y, btn - 10., 44.);
        let d = rect(field.left(), y, field.width() - 104., 44.);
        let e = rect(d.right() + 10., y, 94., 44.);
        let bars = rect(
            output.left() + 18.,
            output.top() + 52.,
            output.width() - 36.,
            output.height() - 93.,
        );
        Self {
            capture,
            review,
            output,
            preview,
            field,
            hint,
            buttons: [a, b, c, d, e],
            bars,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        barcode::Barcode,
        number::{Digits, MAX_DIGITS},
    };

    #[test]
    fn all_content_fits_compact_and_scaled_windows() {
        let code = Barcode::new(Digits::parse(&"0".repeat(MAX_DIGITS)).unwrap());
        for [w, h] in [
            MINIMUM,
            [960., 669.],
            [920., 670.],
            [1040., 740.],
            [1920., 1080.],
        ] {
            let layout = Layout::new(rect(0., 0., w, h));
            assert!(layout.hint.height() >= 80.);
            assert!(layout.preview.height() >= 150.);
            assert!(layout.bars.height() >= 75.);
            assert!(
                layout
                    .buttons
                    .windows(2)
                    .all(|pair| pair[0].right() < pair[1].left())
            );
            for scale in [1., 1.25, 1.5, 2.] {
                assert!(code.bars((layout.bars.width() * scale) as i32).is_some());
            }
        }
    }
}
