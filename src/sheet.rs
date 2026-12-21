//! Render test sheets and digit templates using the same bundled fonts as the UI.
//! Only synthetic text goes through the font rasterizer. It never sees camera data.
use crate::frame::Frame;
use ab_glyph_rasterizer::{Rasterizer, point};
pub use epaint_default_fonts::{HACK_REGULAR, UBUNTU_LIGHT};
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, pen::PathElement},
};

pub fn sample(text: &str) -> Option<Frame> {
    render(text, UBUNTU_LIGHT, 106.0)
}

pub fn render(text: &str, data: &[u8], line_height: f32) -> Option<Frame> {
    const WIDTH: usize = 960;
    const HEIGHT: usize = 480;
    const BAND: usize = HEIGHT / 3;
    let font = FontRef::new(data).ok()?;
    let location = LocationRef::default();
    let metrics = font.metrics(Size::unscaled(), location);
    let scale = line_height / (metrics.ascent - metrics.descent);
    let size = Size::new(scale * f32::from(metrics.units_per_em));
    let advances = font.glyph_metrics(size, location);
    let outlines = font.outline_glyphs();
    let map = font.charmap();
    let mut glyphs = Vec::with_capacity(text.len());
    let mut total = 0.;
    for ch in text.chars() {
        let id = map.map(ch)?;
        let advance = advances.advance_width(id)?;
        glyphs.push((id, advance));
        total += advance;
    }
    if total > WIDTH as f32 || line_height > BAND as f32 {
        return None;
    }
    let mut left = (WIDTH as f32 - total) / 2.;
    let baseline = (BAND as f32 + (metrics.ascent + metrics.descent) * scale) / 2.;
    let mut band = Rasterizer::new(WIDTH, BAND);
    let mut path = Vec::new();
    for (id, advance) in glyphs {
        outlines
            .get(id)?
            .draw(DrawSettings::unhinted(size, location), &mut path)
            .ok()?;
        draw_outline(&mut band, &path, left, baseline);
        path.clear();
        left += advance;
    }

    let mut pixels = vec![249; WIDTH * HEIGHT];
    band.for_each_pixel(|i, coverage| {
        pixels[BAND * WIDTH + i] = (249. - 226. * coverage.clamp(0., 1.)) as u8;
    });
    Frame::new(WIDTH as u32, HEIGHT as u32, pixels)
}

fn draw_outline(band: &mut Rasterizer, path: &[PathElement], left: f32, baseline: f32) {
    use PathElement::*;
    // Font coordinates point up, image coordinates point down.
    let at = |x, y| point(left + x, baseline - y);
    let mut start = point(0., 0.);
    let mut last = start;
    for &element in path {
        let end = match element {
            MoveTo { x, y } => {
                start = at(x, y);
                last = start;
                continue;
            }
            LineTo { x, y } | QuadTo { x, y, .. } | CurveTo { x, y, .. } => at(x, y),
            Close => start,
        };
        match element {
            QuadTo { cx0, cy0, .. } => band.draw_quad(last, at(cx0, cy0), end),
            CurveTo {
                cx0, cy0, cx1, cy1, ..
            } => band.draw_cubic(last, at(cx0, cy0), at(cx1, cy1), end),
            _ => band.draw_line(last, end),
        }
        last = end;
    }
}
