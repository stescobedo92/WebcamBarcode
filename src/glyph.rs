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

#[derive(Clone, Copy)]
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
        result.push(sample_glyph(&ink, left, top, w, h));
    }
    Some(result)
}

/// Rasterize one bounding box onto the fixed grid by sampling block centers.
fn sample_glyph(
    ink: &dyn Fn(usize, usize) -> bool,
    left: usize,
    top: usize,
    w: usize,
    h: usize,
) -> Glyph {
    let mut bits = [0; ROWS];
    for (row, mask) in bits.iter_mut().enumerate() {
        let y = top + (2 * row + 1) * h / (2 * ROWS);
        for col in 0..COLS {
            let x = left + (2 * col + 1) * w / (2 * COLS);
            *mask = (*mask << 1) | u32::from(ink(x, y));
        }
    }
    Glyph {
        bits,
        aspect: w as f32 / h as f32,
    }
}

type Box2d = (usize, usize, usize, usize); // left, top, right, bottom (right/bottom exclusive)
type Pt = (u16, u16);
type SplitCandidate = (f32, Vec<Pt>, Vec<Pt>);

struct Component {
    box2d: Box2d,
    pts: Vec<Pt>,
}

/// Integer 2x bilinear upscale for grayscale images, keeping thin 1-px
/// webcam strokes connected before binarization.
pub fn upscale_gray_2x(gray: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || gray.len() != w.saturating_mul(h) {
        return (Vec::new(), 0, 0);
    }
    let (nw, nh) = (w * 2, h * 2);
    let mut out = vec![0u8; nw * nh];
    for ny in 0..nh {
        let y0 = ny.saturating_sub(1) / 2;
        let y1 = (y0 + 1).min(h - 1);
        let wy: u32 = if ny == 0 {
            0
        } else if ny % 2 == 1 {
            1
        } else {
            3
        };
        let iy = 4 - wy;
        let row0 = &gray[y0 * w..(y0 + 1) * w];
        let row1 = &gray[y1 * w..(y1 + 1) * w];
        let out_row = &mut out[ny * nw..(ny + 1) * nw];
        for (nx, dst) in out_row.iter_mut().enumerate() {
            let x0 = nx.saturating_sub(1) / 2;
            let x1 = (x0 + 1).min(w - 1);
            let wx: u32 = if nx == 0 {
                0
            } else if nx % 2 == 1 {
                1
            } else {
                3
            };
            let ix = 4 - wx;
            let top = ix * u32::from(row0[x0]) + wx * u32::from(row0[x1]);
            let bot = ix * u32::from(row1[x0]) + wx * u32::from(row1[x1]);
            *dst = ((iy * top + wy * bot + 8) >> 4) as u8;
        }
    }
    (out, nw as u32, nh as u32)
}

/// Two-sided stroke-valley binarizer (`0` = ink, `255` = background).
///
/// Unlike a local-mean cutoff, a monotonic step edge (such as the edge of a
/// sheet of paper against a dark desk or bright border) is brighter on at most
/// one side, so `min(max_left, max_right)` and `min(max_up, max_down)` track
/// the dark side and produce zero false ink. Real pen or printed strokes are
/// darker than paper on both sides along at least one axis and survive even
/// under uneven illumination or low webcam contrast.
pub fn stroke_binarize(gray: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let Some(n) = w.checked_mul(h) else {
        return Vec::new();
    };
    if n == 0 || gray.len() != n {
        return Vec::new();
    }
    // Pass already-binary test fixtures straight through without altering strokes.
    if gray.iter().all(|&p| p == 0 || p == 255) {
        return gray.to_vec();
    }

    let r = (h / 9).clamp(10, 36);

    // Paper brightness reference (75th percentile) for adaptive interior floors
    // so fingers, sleeves, or desk edges near the paper border are rejected
    // without losing strokes in dim lighting.
    let mut luma_hist = [0u32; 256];
    for &p in gray {
        luma_hist[p as usize] += 1;
    }
    let rank75 = (n as u64 - 1) * 75 / 100;
    let mut luma_cum = 0u64;
    let mut p75 = 160u8;
    for (value, &freq) in luma_hist.iter().enumerate() {
        luma_cum += u64::from(freq);
        if luma_cum > rank75 {
            p75 = value as u8;
            break;
        }
    }
    let box_floor = (u64::from(p75) * 56 / 100).clamp(65, 100);
    let half_floor = (u64::from(p75) * 50 / 100).clamp(58, 86);

    // Integral image for local box and directional half-window means to exclude
    // dark non-paper regions and border clutter such as fingers holding the page.
    let mut integral = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0u64;
        let row = &gray[y * w..(y + 1) * w];
        for x in 0..w {
            row_sum += u64::from(row[x]);
            integral[(y + 1) * (w + 1) + x + 1] = integral[y * (w + 1) + x + 1] + row_sum;
        }
    }
    let rect_mean = |ry0: usize, ry1: usize, rx0: usize, rx1: usize| -> u64 {
        let sum = integral[ry1 * (w + 1) + rx1] + integral[ry0 * (w + 1) + rx0]
            - integral[ry0 * (w + 1) + rx1]
            - integral[ry1 * (w + 1) + rx0];
        let count = ((ry1 - ry0) * (rx1 - rx0)) as u64;
        sum / count
    };

    // Horizontal directional maxima: max_l in [x-r..x), max_r in (x..x+r].
    let mut bg_h = vec![0u8; n];
    for y in 0..h {
        let row = &gray[y * w..(y + 1) * w];
        let dst = &mut bg_h[y * w..(y + 1) * w];
        for x in 0..w {
            let max_l = row[x.saturating_sub(r)..x]
                .iter()
                .copied()
                .max()
                .unwrap_or(row[x]);
            let max_r = row[(x + 1).min(w)..(x + r + 1).min(w)]
                .iter()
                .copied()
                .max()
                .unwrap_or(row[x]);
            dst[x] = max_l.min(max_r);
        }
    }

    // Vertical directional maxima combined with bg_h, plus dynamic diff histogram.
    let mut bg = vec![0u8; n];
    let mut eligible = vec![false; n];
    let mut diff_hist = [0u32; 256];
    let mut diff_total = 0u32;
    let mut col_buf = vec![0u8; h];
    for x in 0..w {
        for y in 0..h {
            col_buf[y] = gray[y * w + x];
        }
        let x0 = x.saturating_sub(r);
        let x1 = (x + r + 1).min(w);
        let xl4 = x.saturating_sub(4);
        let xr4 = (x + 4).min(w - 1);
        for y in 0..h {
            let idx = y * w + x;
            let pixel = col_buf[y];
            let max_u = col_buf[y.saturating_sub(r)..y]
                .iter()
                .copied()
                .max()
                .unwrap_or(pixel);
            let max_d = col_buf[(y + 1).min(h)..(y + r + 1).min(h)]
                .iter()
                .copied()
                .max()
                .unwrap_or(pixel);
            let local_bg = bg_h[idx].max(max_u.min(max_d));
            bg[idx] = local_bg;

            let y0 = y.saturating_sub(r);
            let y1 = (y + r + 1).min(h);
            let box_mean = rect_mean(y0, y1, x0, x1);
            let l_mean = rect_mean(y0, y1, x0, (x + 1).max(x0 + 1));
            let r_mean = rect_mean(y0, y1, x, x1.max(x + 1).min(w));
            let u_mean = rect_mean(y0, (y + 1).max(y0 + 1), x0, x1);
            let d_mean = rect_mean(y, y1.max(y + 1).min(h), x0, x1);
            let min_half_mean = l_mean.min(r_mean).min(u_mean).min(d_mean);

            let max4 = gray[y * w + xl4]
                .max(gray[y * w + xr4])
                .max(col_buf[y.saturating_sub(4)])
                .max(col_buf[(y + 4).min(h - 1)]);
            let step_halo = max4 >= 236 && max4.saturating_sub(local_bg) >= 50 && box_mean < 220;

            if box_mean >= box_floor && min_half_mean >= half_floor && !step_halo {
                eligible[idx] = true;
                let diff = local_bg.saturating_sub(pixel);
                if diff > 4 {
                    diff_hist[diff as usize] += 1;
                    diff_total += 1;
                }
            }
        }
    }

    if diff_total < 20 {
        return vec![255u8; n];
    }
    let rank95 = (u64::from(diff_total - 1) * 95 / 100) as u32;
    let mut cumulative = 0u32;
    let mut p95 = 0u8;
    for (value, &freq) in diff_hist.iter().enumerate() {
        cumulative += freq;
        if cumulative > rank95 {
            p95 = value as u8;
            break;
        }
    }
    if p95 < 10 {
        return vec![255u8; n];
    }
    let min_delta = (p95 / 4).clamp(6, 11);

    let mut out = vec![255u8; n];
    for i in 0..n {
        if eligible[i] {
            let pixel = gray[i];
            let local_bg = bg[i];
            let diff = local_bg.saturating_sub(pixel);
            if u32::from(pixel) * 100 < u32::from(local_bg) * 95 && diff >= min_delta {
                out[i] = 0;
            }
        }
    }
    out
}

/// Extract 8-connected components after a 3x3 bridge dilation, keeping only
/// true ink pixels per component and filtering to the dominant horizontal
/// digit line.
fn extract_dominant_line_components(
    binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
) -> Option<Vec<Component>> {
    if width == 0 || height == 0 || binary.len() != width.saturating_mul(height) {
        return None;
    }
    if width > u16::MAX as usize || height > u16::MAX as usize {
        return None;
    }
    let n = width * height;
    let mut ink = vec![false; n];
    for (dst, &p) in ink.iter_mut().zip(binary) {
        *dst = p < 128;
    }
    // Bridge 1-2 px breaks in thin pen strokes before connected-component search.
    let mut bridged = vec![false; n];
    for y in 0..height {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(height - 1);
        for x in 0..width {
            if !ink[y * width + x] {
                continue;
            }
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(width - 1);
            for ny in y0..=y1 {
                let row = ny * width;
                for nx in x0..=x1 {
                    bridged[row + nx] = true;
                }
            }
        }
    }

    let max_bh = if full_frame { height * 4 / 5 } else { height };
    let mut seen = vec![false; n];
    let mut stack = Vec::new();
    let mut comps = Vec::new();
    let mut raw_count = 0usize;
    for start in 0..n {
        if !bridged[start] || seen[start] {
            continue;
        }
        raw_count += 1;
        if raw_count > 8192 {
            return None;
        }
        seen[start] = true;
        stack.push(start);
        let mut left = width;
        let mut top = height;
        let mut right = 0usize;
        let mut bottom = 0usize;
        let mut pts = Vec::new();
        while let Some(index) = stack.pop() {
            let x = index % width;
            let y = index / width;
            if ink[index] {
                pts.push((x as u16, y as u16));
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(height - 1);
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(width - 1);
            for ny in y0..=y1 {
                let row = ny * width;
                for nx in x0..=x1 {
                    let next = row + nx;
                    if bridged[next] && !seen[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        if pts.len() < 8 || left >= right || top >= bottom {
            continue;
        }
        let bw = right - left;
        let bh = bottom - top;
        if bw > width * 4 / 5 || bh > max_bh {
            continue;
        }
        if full_frame
            && (left <= 6
                || right >= width.saturating_sub(6)
                || top <= 3
                || bottom >= height.saturating_sub(3))
        {
            continue;
        }
        comps.push(Component {
            box2d: (left, top, right, bottom),
            pts,
        });
    }
    if comps.is_empty() {
        return None;
    }

    let min_tall = (height / 18).max(14);
    let tall_indices: Vec<usize> = comps
        .iter()
        .enumerate()
        .filter(|(_, c)| (c.box2d.3 - c.box2d.1) >= min_tall && c.pts.len() >= 16)
        .map(|(i, _)| i)
        .collect();
    if tall_indices.is_empty() {
        return None;
    }

    let mut best_members: Vec<usize> = Vec::new();
    let mut best_score = 0usize;
    for seed_idx in tall_indices {
        let (sl, st, sr, sb) = comps[seed_idx].box2d;
        let sh = sb - st;
        let cx_seed_2 = sl + sr;
        let cy_seed_2 = st + sb;
        let mut members = Vec::new();
        let mut mt = height;
        let mut mb = 0usize;
        let mut score = 0usize;
        for (i, c) in comps.iter().enumerate() {
            let (cl, ct, cr, cb) = c.box2d;
            let cbh = cb - ct;
            if cbh * 100 <= sh * 175
                && (ct + cb).abs_diff(cy_seed_2) * 100
                    <= sh * 140 + (cl + cr).abs_diff(cx_seed_2) * 18
            {
                members.push(i);
                mt = mt.min(ct);
                mb = mb.max(cb);
                score += c.pts.len();
            }
        }
        if mb > mt && mb - mt <= max_bh && score > best_score {
            best_score = score;
            best_members = members;
        }
    }
    if best_members.is_empty() {
        return None;
    }
    let mut selected = vec![false; comps.len()];
    for idx in best_members {
        selected[idx] = true;
    }
    let mut line: Vec<Component> = comps
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| selected[i].then_some(c))
        .collect();
    line.sort_by_key(|c| c.box2d.0);
    Some(line)
}

/// Tight bounding box `(x, y, width, height)` of the dominant horizontal digit
/// line in a binary (`0` = ink, `255` = paper) image.
pub fn locate_dominant_line_box(
    binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
) -> Option<(usize, usize, usize, usize)> {
    let line = extract_dominant_line_components(binary, width, height, full_frame)?;
    let left = line.iter().map(|c| c.box2d.0).min()?;
    let top = line.iter().map(|c| c.box2d.1).min()?;
    let right = line.iter().map(|c| c.box2d.2).max()?;
    let bottom = line.iter().map(|c| c.box2d.3).max()?;
    if right <= left || bottom <= top {
        return None;
    }
    Some((left, top, right - left, bottom - top))
}

/// Render only the dominant horizontal digit line onto a clean white canvas
/// with a 20-px quiet border (`0` = ink, `255` = paper), stripping paper edges
/// and background clutter before sending to whitelisted Tesseract.
pub fn clean_dominant_line_mask(
    binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
) -> Option<(Vec<u8>, u32, u32)> {
    const PAD: usize = 20;
    let line = extract_dominant_line_components(binary, width, height, full_frame)?;
    let left = line.iter().map(|c| c.box2d.0).min()?;
    let top = line.iter().map(|c| c.box2d.1).min()?;
    let right = line.iter().map(|c| c.box2d.2).max()?;
    let bottom = line.iter().map(|c| c.box2d.3).max()?;
    if right <= left || bottom <= top {
        return None;
    }
    let out_w = (right - left) + PAD * 2;
    let out_h = (bottom - top) + PAD * 2;
    let mut out = vec![255u8; out_w * out_h];
    for comp in &line {
        for &(px, py) in &comp.pts {
            let ox = usize::from(px) - left + PAD;
            let oy = usize::from(py) - top + PAD;
            out[oy * out_w + ox] = 0;
        }
    }
    Some((out, out_w as u32, out_h as u32))
}

fn component_from_pts(pts: Vec<(u16, u16)>) -> Option<Component> {
    if pts.is_empty() {
        return None;
    }
    let mut left = usize::MAX;
    let mut top = usize::MAX;
    let mut right = 0usize;
    let mut bottom = 0usize;
    for &(px, py) in &pts {
        let (x, y) = (usize::from(px), usize::from(py));
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
    }
    Some(Component {
        box2d: (left, top, right, bottom),
        pts,
    })
}

fn glyph_from_component(group: &Component) -> Glyph {
    let (left, top, right, bottom) = group.box2d;
    let bw = (right - left).max(1);
    let bh = (bottom - top).max(1);
    let mut bits = [0u32; ROWS];
    for &(px, py) in &group.pts {
        let row = ((usize::from(py) - top) * ROWS / bh).min(ROWS - 1);
        let col = ((usize::from(px) - left) * COLS / bw).min(COLS - 1);
        bits[row] |= 1 << (COLS - 1 - col);
    }
    Glyph {
        bits,
        aspect: bw as f32 / bh as f32,
    }
}

fn best_digit_score(glyph: &Glyph) -> (usize, f32, f32) {
    let mut scores = [f32::INFINITY; 10];
    for (score, variants) in scores.iter_mut().zip(hand_templates()) {
        for reference in variants {
            *score = score.min(chamfer_score(glyph, reference));
        }
    }
    let mut digit = 0usize;
    let mut best = f32::INFINITY;
    for (i, &score) in scores.iter().enumerate() {
        if score < best {
            best = score;
            digit = i;
        }
    }
    let second = scores
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != digit)
        .map(|(_, &score)| score)
        .fold(f32::INFINITY, f32::min);
    (digit, best, second)
}

fn classify_handwritten_glyphs(shapes: &[Glyph]) -> Option<Digits> {
    let mut text = String::with_capacity(shapes.len());
    for glyph in shapes {
        let (digit, best, second) = best_digit_score(glyph);
        if best > 0.28 || second - best < 0.012 {
            return None;
        }
        text.push(char::from(b'0' + digit as u8));
    }
    Digits::parse(&text).ok()
}

/// 2D connected-component digit segmentation with fragment attachment,
/// recognition-guided touching-digit splitting, and per-component mask
/// rasterization.
fn segment_components(
    binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
) -> Option<Vec<Glyph>> {
    let line = extract_dominant_line_components(binary, width, height, full_frame)?;
    let line_top = line.iter().map(|c| c.box2d.1).min()?;
    let line_bottom = line.iter().map(|c| c.box2d.3).max()?;
    let line_h = line_bottom.saturating_sub(line_top);
    if line_h < 10 {
        return None;
    }

    // Use the median tall-component height instead of the union line height so
    // tilted sheets do not inflate fragment/core thresholds.
    let min_tall = (height / 18).max(14);
    let mut tall_hs: Vec<usize> = line
        .iter()
        .filter_map(|c| {
            let bh = c.box2d.3 - c.box2d.1;
            (bh >= min_tall && c.pts.len() >= 40).then_some(bh)
        })
        .collect();
    let med_h = if tall_hs.is_empty() {
        line_h
    } else {
        tall_hs.sort_unstable();
        tall_hs[tall_hs.len() / 2]
    };

    let mut cores = Vec::new();
    let mut frags = Vec::new();
    for comp in line {
        let bh = comp.box2d.3 - comp.box2d.1;
        if bh * 100 >= med_h * 55 {
            cores.push(comp);
        } else {
            frags.push(comp);
        }
    }
    if cores.is_empty() {
        return None;
    }

    // Merge two full-height cores only when one horizontally overlaps >= 60% of the narrower core.
    let mut merged: Vec<Component> = Vec::with_capacity(cores.len());
    for comp in cores {
        let should_merge = merged.last().is_some_and(|prev| {
            let overlap = prev
                .box2d
                .2
                .min(comp.box2d.2)
                .saturating_sub(prev.box2d.0.max(comp.box2d.0));
            let min_w = (prev.box2d.2 - prev.box2d.0)
                .min(comp.box2d.2 - comp.box2d.0)
                .max(1);
            overlap * 100 >= min_w * 60
        });
        if should_merge {
            let prev = merged.last_mut()?;
            prev.box2d = (
                prev.box2d.0.min(comp.box2d.0),
                prev.box2d.1.min(comp.box2d.1),
                prev.box2d.2.max(comp.box2d.2),
                prev.box2d.3.max(comp.box2d.3),
            );
            prev.pts.extend(comp.pts);
        } else {
            merged.push(comp);
        }
    }

    // Attach small stroke fragments (serifs, bars, broken curves) only when
    // tightly adjacent to their nearest core in both x and y.
    for frag in frags {
        let fb = frag.box2d;
        let (best_idx, best_dx) = merged
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let dx = g
                    .box2d
                    .0
                    .saturating_sub(fb.2)
                    .max(fb.0.saturating_sub(g.box2d.2));
                (i, dx)
            })
            .min_by_key(|&(_, dx)| dx)?;
        let gb = merged[best_idx].box2d;
        let core_h = gb.3 - gb.1;
        if best_dx <= core_h * 15 / 100 && fb.1 <= gb.3 + core_h / 5 && fb.3 + core_h / 4 >= gb.1 {
            let g = &mut merged[best_idx];
            g.box2d = (
                g.box2d.0.min(fb.0),
                g.box2d.1.min(fb.1),
                g.box2d.2.max(fb.2),
                g.box2d.3.max(fb.3),
            );
            g.pts.extend(frag.pts);
        }
    }

    // Split wide groups holding touching digits at a balanced full-height
    // column valley, committing moderate-aspect splits only when both halves
    // score better than the unsplit glyph (so wide single digits like `5` stay whole).
    let mut idx = 0;
    while idx < merged.len() && merged.len() < MAX_DIGITS {
        let (left, top, right, bottom) = merged[idx].box2d;
        let bw = right - left;
        let bh = bottom - top;
        if bw as f32 <= bh as f32 * 1.18 {
            idx += 1;
            continue;
        }
        let mut col_counts = vec![0usize; bw];
        for &(px, _) in &merged[idx].pts {
            col_counts[usize::from(px) - left] += 1;
        }
        let min_side = (bh * 30 / 100).max(4);
        let mf = min_side.max(bw * 22 / 100);
        let mt = bw.saturating_sub(min_side.max(bw * 22 / 100));
        if mt <= mf {
            idx += 1;
            continue;
        }
        let k = ((bw as f32 / (0.78 * bh as f32).max(1.0)).round() as usize).max(2);
        let target_rel = bw as f32 / k as f32;
        let max_valley_cnt = (bh / 12).max(5);
        let mut best_split: Option<SplitCandidate> = None;
        for (rel_c, &cnt) in col_counts.iter().enumerate().take(mt).skip(mf) {
            if cnt > max_valley_cnt {
                continue;
            }
            let split_x = (left + rel_c) as u16;
            let mut l_min_y = u16::MAX;
            let mut l_max_y = 0u16;
            let mut l_min_x = u16::MAX;
            let mut l_max_x = 0u16;
            let mut l_count = 0usize;
            let mut r_min_y = u16::MAX;
            let mut r_max_y = 0u16;
            let mut r_count = 0usize;
            for &(px, py) in &merged[idx].pts {
                if px < split_x {
                    l_min_y = l_min_y.min(py);
                    l_max_y = l_max_y.max(py);
                    l_min_x = l_min_x.min(px);
                    l_max_x = l_max_x.max(px);
                    l_count += 1;
                } else {
                    r_min_y = r_min_y.min(py);
                    r_max_y = r_max_y.max(py);
                    r_count += 1;
                }
            }
            if l_count == 0 || r_count == 0 {
                continue;
            }
            let lh = usize::from(l_max_y - l_min_y) + 1;
            let rh = usize::from(r_max_y - r_min_y) + 1;
            let lw = usize::from(l_max_x - l_min_x) + 1;
            if lh * 100 >= bh * 62 && rh * 100 >= bh * 62 && lw * 100 <= bh * 118 {
                let cost = cnt as f32 + (rel_c as f32 - target_rel).abs() * 8.0 / bw as f32;
                if best_split.as_ref().is_none_or(|best| cost < best.0) {
                    let mut l_pts = Vec::with_capacity(l_count);
                    let mut r_pts = Vec::with_capacity(r_count);
                    for &pt in &merged[idx].pts {
                        if pt.0 < split_x {
                            l_pts.push(pt);
                        } else {
                            r_pts.push(pt);
                        }
                    }
                    best_split = Some((cost, l_pts, r_pts));
                }
            }
        }
        if let Some((_, l_pts, r_pts)) = best_split
            && let (Some(left_comp), Some(right_comp)) =
                (component_from_pts(l_pts), component_from_pts(r_pts))
        {
            let (_, unsplit_best, _) = best_digit_score(&glyph_from_component(&merged[idx]));
            let (_, left_best, _) = best_digit_score(&glyph_from_component(&left_comp));
            let (_, right_best, _) = best_digit_score(&glyph_from_component(&right_comp));
            if bw as f32 > bh as f32 * 1.45 || left_best.max(right_best) < unsplit_best {
                merged[idx] = left_comp;
                merged.insert(idx + 1, right_comp);
            } else {
                idx += 1;
            }
        } else {
            idx += 1;
        }
    }

    if merged.is_empty() || merged.len() > MAX_DIGITS {
        return None;
    }
    merged.sort_by_key(|g| g.box2d.0);

    // Rasterize each digit from ONLY its own member pixels so overhanging bars
    // from adjacent digits never contaminate neighboring glyphs.
    let glyphs = merged.iter().map(glyph_from_component).collect();
    Some(glyphs)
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

fn sheared(glyph: &Glyph, slope: f32) -> Glyph {
    let mut bits = [0; ROWS];
    for (row, mask) in bits.iter_mut().enumerate() {
        let shift = ((ROWS - 1 - row) as f32 * slope).round() as i32;
        for col in 0..COLS {
            let source = col as i32 - shift;
            if (0..COLS as i32).contains(&source)
                && glyph.bits[row] >> (COLS - 1 - source as usize) & 1 == 1
            {
                *mask |= 1 << (COLS - 1 - col);
            }
        }
    }
    Glyph {
        bits,
        aspect: glyph.aspect,
    }
}

/// Rasterize unit-box pen paths (x and y in `0.0..=1.0` over the
/// digit's own bounding box) onto the glyph grid.
fn stroke_glyph(paths: &[&[(f32, f32)]], aspect: f32) -> Glyph {
    let mut bits = [0; ROWS];
    let plot = |x: f32, y: f32, bits: &mut [u32; ROWS]| {
        let col = (x.clamp(0.0, 1.0) * (COLS - 1) as f32).round() as usize;
        let row = (y.clamp(0.0, 1.0) * (ROWS - 1) as f32).round() as usize;
        bits[row] |= 1 << (COLS - 1 - col);
    };
    for path in paths {
        for segment in path.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            let steps = ((b.0 - a.0).abs() * COLS as f32)
                .max((b.1 - a.1).abs() * ROWS as f32)
                .ceil()
                .max(1.0) as i32;
            for step in 0..=steps {
                let t = step as f32 / steps as f32;
                plot(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, &mut bits);
            }
        }
        if let [only] = path {
            plot(only.0, only.1, &mut bits);
        }
    }
    Glyph { bits, aspect }
}

fn arc_points(center: (f32, f32), radii: (f32, f32), from: f32, to: f32) -> Vec<(f32, f32)> {
    (0..=24)
        .map(|step| {
            let t = from + (to - from) * step as f32 / 24.0;
            (center.0 + radii.0 * t.cos(), center.1 + radii.1 * t.sin())
        })
        .collect()
}

/// Hand-styled single-stroke digit forms. Keeping all handwritten templates at
/// uniform 1-cell skeleton thickness prevents filled printed glyphs (like `0`,
/// `8`, or `9`) from unfairly attracting thin pen strokes in chamfer matching.
fn stroke_templates() -> [Vec<Glyph>; 10] {
    use std::f32::consts::{PI, TAU};
    let full = |center, radii| arc_points(center, radii, 0.0, TAU);
    let mut per_digit: [Vec<Glyph>; 10] = Default::default();
    per_digit[0].push(stroke_glyph(&[&full((0.5, 0.5), (0.42, 0.48))], 0.62));
    per_digit[1].push(stroke_glyph(
        &[
            &[(0.15, 0.28), (0.62, 0.02), (0.62, 0.98)],
            &[(0.25, 0.98), (0.95, 0.98)],
        ],
        0.48,
    ));
    per_digit[1].push(stroke_glyph(
        &[&[(0.28, 0.52), (0.68, 0.02), (0.95, 0.96), (0.04, 0.98)]],
        0.44,
    ));
    per_digit[1].push(stroke_glyph(
        &[&[(0.3, 0.3), (0.62, 0.0), (0.62, 1.0)]],
        0.30,
    ));
    let mut two = arc_points((0.5, 0.26), (0.38, 0.24), PI, -0.4);
    two.extend([(0.12, 0.98), (0.92, 0.98)]);
    per_digit[2].push(stroke_glyph(&[&two], 0.62));
    let mut two_wide = arc_points((0.36, 0.18), (0.30, 0.16), -2.7, 0.35);
    two_wide.extend([(0.04, 0.90), (0.96, 0.98)]);
    per_digit[2].push(stroke_glyph(&[&two_wide], 0.68));
    per_digit[3].push(stroke_glyph(
        &[
            &arc_points((0.48, 0.25), (0.36, 0.23), -1.2, 1.9),
            &arc_points((0.48, 0.74), (0.4, 0.24), -1.9, 1.2),
        ],
        0.6,
    ));
    per_digit[3].push(stroke_glyph(
        &[
            &arc_points((0.45, 0.20), (0.38, 0.18), -2.3, 1.3),
            &arc_points((0.45, 0.65), (0.46, 0.33), -1.5, 2.2),
        ],
        0.72,
    ));
    per_digit[4].push(stroke_glyph(
        &[
            &[(0.62, 0.0), (0.08, 0.62), (0.95, 0.62)],
            &[(0.68, 0.16), (0.68, 1.0)],
        ],
        0.66,
    ));
    per_digit[4].push(stroke_glyph(
        &[
            &[(0.24, 0.04), (0.05, 0.45), (0.55, 0.55), (0.92, 0.45)],
            &[(0.94, 0.02), (0.82, 0.98)],
        ],
        0.58,
    ));
    let mut five = vec![(0.88, 0.02), (0.15, 0.02), (0.12, 0.42)];
    five.extend(arc_points((0.48, 0.68), (0.38, 0.28), -1.4, 2.4));
    per_digit[5].push(stroke_glyph(&[&five], 0.6));
    let mut five_wide = vec![(0.96, 0.05), (0.24, 0.04), (0.08, 0.40)];
    five_wide.extend(arc_points((0.36, 0.68), (0.35, 0.28), -1.5, 2.6));
    per_digit[5].push(stroke_glyph(&[&five_wide], 0.75));
    per_digit[6].push(stroke_glyph(
        &[
            &full((0.5, 0.7), (0.38, 0.28)),
            &[(0.8, 0.04), (0.45, 0.3), (0.2, 0.6)],
        ],
        0.6,
    ));
    per_digit[6].push(stroke_glyph(
        &[
            &full((0.52, 0.70), (0.46, 0.27)),
            &[(0.58, 0.03), (0.22, 0.32), (0.05, 0.68)],
        ],
        0.74,
    ));
    per_digit[7].push(stroke_glyph(
        &[&[(0.08, 0.03), (0.95, 0.03), (0.35, 1.0)]],
        0.6,
    ));
    per_digit[7].push(stroke_glyph(
        &[
            &[(0.08, 0.03), (0.95, 0.03), (0.35, 1.0)],
            &[(0.4, 0.54), (0.74, 0.48)],
        ],
        0.6,
    ));
    per_digit[8].push(stroke_glyph(
        &[
            &full((0.5, 0.26), (0.34, 0.24)),
            &full((0.5, 0.74), (0.4, 0.25)),
        ],
        0.62,
    ));
    per_digit[9].push(stroke_glyph(
        &[
            &full((0.5, 0.28), (0.38, 0.26)),
            &[(0.85, 0.35), (0.55, 1.0)],
        ],
        0.6,
    ));
    per_digit
}

/// Uniform pen-stroke templates and slanted variants per digit.
fn hand_templates() -> &'static [Vec<Glyph>; 10] {
    static VARIANTS: OnceLock<[Vec<Glyph>; 10]> = OnceLock::new();
    VARIANTS.get_or_init(|| {
        let mut per_digit: [Vec<Glyph>; 10] = Default::default();
        for (digit, glyphs) in stroke_templates().into_iter().enumerate() {
            for glyph in &glyphs {
                for slope in [-0.18, 0.0, 0.18] {
                    per_digit[digit].push(sheared(glyph, slope));
                }
            }
        }
        per_digit
    })
}

/// Two-pass 3-4 chamfer distance to the nearest ink cell.
fn distance_transform(glyph: &Glyph) -> [f32; ROWS * COLS] {
    let mut dist = [f32::INFINITY; ROWS * COLS];
    for row in 0..ROWS {
        for col in 0..COLS {
            if glyph.bits[row] >> (COLS - 1 - col) & 1 == 1 {
                dist[row * COLS + col] = 0.0;
            }
        }
    }
    for row in 0..ROWS {
        for col in 0..COLS {
            let i = row * COLS + col;
            if col > 0 {
                dist[i] = dist[i].min(dist[i - 1] + 1.0);
            }
            if row > 0 {
                dist[i] = dist[i].min(dist[i - COLS] + 1.0);
                if col > 0 {
                    dist[i] = dist[i].min(dist[i - COLS - 1] + 1.5);
                }
                if col + 1 < COLS {
                    dist[i] = dist[i].min(dist[i - COLS + 1] + 1.5);
                }
            }
        }
    }
    for row in (0..ROWS).rev() {
        for col in (0..COLS).rev() {
            let i = row * COLS + col;
            if col + 1 < COLS {
                dist[i] = dist[i].min(dist[i + 1] + 1.0);
            }
            if row + 1 < ROWS {
                dist[i] = dist[i].min(dist[i + COLS] + 1.0);
                if col + 1 < COLS {
                    dist[i] = dist[i].min(dist[i + COLS + 1] + 1.5);
                }
                if col > 0 {
                    dist[i] = dist[i].min(dist[i + COLS - 1] + 1.5);
                }
            }
        }
    }
    dist
}

/// Stroke-width tolerant shape score in roughly `0.0..=1.0`.
fn chamfer_score(a: &Glyph, b: &Glyph) -> f32 {
    const CAP: f32 = 12.0;
    fn mean_capped(from: &Glyph, to: &[f32; ROWS * COLS]) -> Option<f32> {
        let mut sum = 0.0;
        let mut count = 0usize;
        for row in 0..ROWS {
            for col in 0..COLS {
                if from.bits[row] >> (COLS - 1 - col) & 1 == 1 {
                    sum += to[row * COLS + col].min(CAP);
                    count += 1;
                }
            }
        }
        (count > 0).then(|| sum / count as f32 / CAP)
    }
    let Some(ab) = mean_capped(a, &distance_transform(b)) else {
        return f32::INFINITY;
    };
    let Some(ba) = mean_capped(b, &distance_transform(a)) else {
        return f32::INFINITY;
    };
    (ab + ba) / 2.0 + 0.12 * (a.aspect - b.aspect).abs()
}

/// Best-effort reader for separated handwritten digits from an already
/// binarized (`0` = ink, `255` = background) image. Passing `full_frame = true`
/// keeps outer-border noise filtering active without re-cropping.
pub fn recognize_handwritten_binary(
    binary: &[u8],
    width: usize,
    height: usize,
    full_frame: bool,
) -> Option<Digits> {
    let shapes = segment_components(binary, width, height, full_frame)?;
    classify_handwritten_glyphs(&shapes)
}

/// Best-effort reader for separated handwritten digits on a single-line crop
/// (grayscale or binary `0/255`). Suggestions must always be surfaced as
/// uncertain so a human verifies every digit against the image.
pub fn recognize_handwritten(pixels: &[u8], width: u32) -> Option<Digits> {
    let w = width as usize;
    if w == 0 || !pixels.len().is_multiple_of(w) {
        return None;
    }
    let h = pixels.len() / w;
    if h == 0 {
        return None;
    }
    let already_binary = pixels.iter().all(|&p| p == 0 || p == 255);
    let (binary, bin_w, bin_h) = if already_binary {
        (pixels.to_vec(), w, h)
    } else if h < 360 && w <= 2048 {
        let (up, up_w, up_h) = upscale_gray_2x(pixels, width, h as u32);
        (
            stroke_binarize(&up, up_w, up_h),
            up_w as usize,
            up_h as usize,
        )
    } else {
        (stroke_binarize(pixels, width, h as u32), w, h)
    };
    recognize_handwritten_binary(&binary, bin_w, bin_h, false)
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

    /// Hand-drawn style stroke fixture: thin slanted pen strokes, nothing
    /// like the filled printed templates the strict reader expects.
    fn drawn(text: &str) -> (Vec<u8>, u32) {
        let width = text.len() * 64 + 24;
        let height = 110usize;
        let mut page = vec![255u8; width * height];
        fn plot(page: &mut [u8], width: usize, x: i32, y: i32) {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (px, py) = (x + dx, y + dy);
                    if px >= 0 && py >= 0 && (px as usize) < width {
                        let index = py as usize * width + px as usize;
                        if index < page.len() {
                            page[index] = 0;
                        }
                    }
                }
            }
        }
        fn line(page: &mut [u8], width: usize, a: (i32, i32), b: (i32, i32)) {
            let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
            for step in 0..=steps {
                plot(
                    page,
                    width,
                    a.0 + (b.0 - a.0) * step / steps,
                    a.1 + (b.1 - a.1) * step / steps,
                );
            }
        }
        fn arc(
            page: &mut [u8],
            width: usize,
            center: (f32, f32),
            radii: (f32, f32),
            from: f32,
            to: f32,
        ) {
            let steps = 40;
            let mut previous = None;
            for step in 0..=steps {
                let t = from + (to - from) * step as f32 / steps as f32;
                let point = (
                    (center.0 + radii.0 * t.cos()).round() as i32,
                    (center.1 + radii.1 * t.sin()).round() as i32,
                );
                if let Some(previous) = previous {
                    line(page, width, previous, point);
                }
                previous = Some(point);
            }
        }
        for (index, digit) in text.bytes().enumerate() {
            let ox = 14 + index as i32 * 64;
            let oy = 18;
            let p = |x: i32, y: i32| (ox + x + (72 - y) / 6, oy + y);
            let seg = |page: &mut Vec<u8>, a: (i32, i32), b: (i32, i32)| {
                line(page, width, p(a.0, a.1), p(b.0, b.1));
            };
            let curve = |page: &mut Vec<u8>, c: (f32, f32), r: (f32, f32), a: f32, b: f32| {
                let shifted = (ox as f32 + c.0 + (72.0 - c.1) / 6.0, oy as f32 + c.1);
                arc(page, width, shifted, r, a, b);
            };
            match digit {
                b'0' => curve(&mut page, (20., 36.), (15., 30.), 0., std::f32::consts::TAU),
                b'1' => {
                    seg(&mut page, (8, 22), (24, 6));
                    seg(&mut page, (24, 6), (24, 66));
                    seg(&mut page, (12, 66), (36, 66));
                }
                b'2' => {
                    curve(
                        &mut page,
                        (20., 20.),
                        (14., 14.),
                        std::f32::consts::PI,
                        -0.5,
                    );
                    seg(&mut page, (33, 26), (8, 64));
                    seg(&mut page, (8, 64), (36, 64));
                }
                b'3' => {
                    seg(&mut page, (10, 10), (26, 4));
                    seg(&mut page, (26, 4), (34, 14));
                    seg(&mut page, (34, 14), (21, 27));
                    seg(&mut page, (21, 27), (36, 39));
                    seg(&mut page, (36, 39), (31, 59));
                    seg(&mut page, (31, 59), (15, 66));
                    seg(&mut page, (15, 66), (6, 57));
                }
                b'4' => {
                    seg(&mut page, (27, 6), (7, 44));
                    seg(&mut page, (7, 44), (36, 44));
                    seg(&mut page, (28, 14), (28, 68));
                }
                b'5' => {
                    seg(&mut page, (34, 6), (10, 6));
                    seg(&mut page, (10, 6), (9, 34));
                    curve(&mut page, (19., 48.), (15., 16.), -1.5, 2.6);
                }
                b'6' => {
                    curve(&mut page, (20., 48.), (15., 16.), 0., std::f32::consts::TAU);
                    seg(&mut page, (30, 8), (12, 38));
                }
                b'7' => {
                    seg(&mut page, (6, 8), (36, 8));
                    seg(&mut page, (36, 8), (16, 68));
                }
                b'8' => {
                    curve(&mut page, (20., 20.), (12., 13.), 0., std::f32::consts::TAU);
                    curve(&mut page, (20., 50.), (15., 16.), 0., std::f32::consts::TAU);
                }
                _ => {
                    curve(&mut page, (20., 22.), (15., 15.), 0., std::f32::consts::TAU);
                    seg(&mut page, (34, 28), (23, 66));
                }
            }
        }
        (page, width as u32)
    }

    #[test]
    fn relaxed_reader_reads_separated_handwritten_digits() {
        for text in ["123456", "7089", "00123"] {
            let (page, width) = drawn(text);
            let digits = recognize_handwritten(&page, width)
                .unwrap_or_else(|| panic!("no suggestion for {text}"));
            assert_eq!(digits.as_str(), text);
        }
    }

    #[test]
    fn stroke_binarize_ignores_paper_edges_and_keeps_faint_strokes() {
        let (w, h) = (320usize, 140usize);
        let mut gray = vec![30u8; w * h];
        // Paper sheet inside the crop with dark desk borders on both sides.
        for y in 0..h {
            for x in 45..275 {
                gray[y * w + x] = 165;
            }
        }
        // Thin low-contrast pen stroke (~88% of local paper luma).
        for y in 40..100 {
            for x in 158..161 {
                gray[y * w + x] = 145;
            }
        }
        let binary = stroke_binarize(&gray, w as u32, h as u32);
        // Paper-to-desk step borders must stay white (no false edge ink).
        for y in 0..h {
            for x in [44, 45, 46, 274, 275, 276] {
                assert_eq!(binary[y * w + x], 255, "false border ink at ({x},{y})");
            }
        }
        // The thin pen stroke inside the paper must survive.
        assert_eq!(binary[70 * w + 159], 0, "faint pen stroke must be ink");
    }

    #[test]
    fn tilted_line_with_right_edge_distractor_and_wide_five() {
        // Place "123456" on an ~8 degree upward slope with a wide handwritten
        // `5` (aspect > 1.2) and a detached blob right of `6` (simulating
        // fingers holding the paper edge).
        let (src, src_w) = drawn("123456");
        let src_w = src_w as usize;
        let src_h = src.len() / src_w;
        let (w, h) = (src_w + 120, src_h + 100);
        let mut page = vec![255u8; w * h];
        for (index, _) in "123456".bytes().enumerate() {
            let x0 = 14 + index * 64;
            let x1 = (x0 + 60).min(src_w);
            let y_shift = 70 - index * 11;
            let widen_five = index == 4;
            for y in 0..src_h {
                for x in x0..x1 {
                    if src[y * src_w + x] == 0 {
                        let rel_x = x - x0;
                        let dx = if widen_five {
                            x0 + rel_x * 135 / 100
                        } else if index > 4 {
                            x + 18
                        } else {
                            x
                        };
                        let dy = y + y_shift;
                        if dx < w && dy < h {
                            page[dy * w + dx] = 0;
                            if widen_five && dx + 1 < w {
                                page[dy * w + dx + 1] = 0;
                            }
                        }
                    }
                }
            }
        }
        // Add a detached dark fragment 26 px past digit `6` at `6`'s vertical level.
        let blob_x0 = 14 + 5 * 64 + 18 + 68;
        for y in 52..82 {
            for x in blob_x0..(blob_x0 + 18) {
                if x < w && y < h {
                    page[y * w + x] = 0;
                }
            }
        }
        let digits = recognize_handwritten_binary(&page, w, h, false)
            .expect("tilted 123456 with wide 5 and right distractor must be read");
        assert_eq!(digits.as_str(), "123456");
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
