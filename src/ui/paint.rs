use super::layout::{Layout, rect};
use crate::{
    camera::Problem,
    frame::{DEFAULT_MARGIN_X, DEFAULT_MARGIN_Y},
    i18n::Strings,
    number::{Invalid, MAX_DIGITS},
    ocr::Reading,
    quality::QualityVerdict,
    workflow::{Source, Workflow},
};
use eframe::egui::*;

pub const INK: Color32 = Color32::from_rgb(20, 42, 57);
pub const MUTED: Color32 = Color32::from_rgb(67, 90, 108);
pub const TEAL: Color32 = Color32::from_rgb(0, 115, 104);
pub const LINE: Color32 = Color32::from_rgb(212, 224, 232);
pub const WHITE: Color32 = Color32::WHITE;
pub const AMBER: Color32 = Color32::from_rgb(135, 69, 9);
const MINT: Color32 = Color32::from_rgb(216, 247, 238);
const SOFT: Color32 = Color32::from_rgb(232, 239, 243);
const AQUA: Color32 = Color32::from_rgb(80, 225, 193);
const CREAM: Color32 = Color32::from_rgb(255, 245, 229);

pub fn label(
    p: &Painter,
    pos: Pos2,
    align: Align2,
    value: impl ToString,
    size: f32,
    color: Color32,
) {
    p.text(pos, align, value, FontId::proportional(size), color);
}

pub fn button(ui: &mut Ui, area: Rect, name: &str, enabled: bool, primary: bool) -> bool {
    let response = ui.interact(
        area,
        ui.make_persistent_id(name),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let hovered = response.hovered();
    let (bg, fg, border) = if !enabled {
        (SOFT, MUTED, SOFT)
    } else if response.is_pointer_button_down_on() {
        (Color32::from_rgb(0, 78, 72), WHITE, TEAL)
    } else if primary {
        let fill = if hovered {
            Color32::from_rgb(0, 97, 88)
        } else {
            TEAL
        };
        (fill, WHITE, fill)
    } else if hovered {
        (MINT, TEAL, TEAL)
    } else {
        (WHITE, INK, Color32::from_rgb(176, 196, 208))
    };
    let p = ui.painter();
    p.rect(area, 9., bg, (1., border), StrokeKind::Inside);
    if enabled && response.has_focus() {
        p.rect_stroke(area.expand(2.), 11., (2., TEAL), StrokeKind::Outside);
    }
    label(p, area.center(), Align2::CENTER_CENTER, name, 16., fg);
    enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub fn header(
    p: &Painter,
    screen: Rect,
    l: &Layout,
    state: &Workflow,
    strings: &Strings,
    symbology_tag: &str,
) {
    p.rect_filled(screen, 0., Color32::from_rgb(242, 246, 249));
    let y = (screen.top() + l.capture.top()) / 2.;
    let x = l.capture.left();
    p.rect_filled(rect(x, y - 22., 44., 44.), 12., TEAL);
    for (offset, w) in [(10., 2.), (15., 4.), (22., 2.), (27., 1.), (31., 3.)] {
        p.rect_filled(rect(x + offset, y - 11., w, 22.), 0., WHITE);
    }
    let brand = p.text(
        pos2(x + 57., y),
        Align2::LEFT_CENTER,
        strings.app_title,
        FontId::proportional(28.),
        INK,
    );
    p.rect_filled(rect(brand.right() + 18., y - 11., 1., 22.), 0., LINE);
    label(
        p,
        pos2(brand.right() + 36., y),
        Align2::LEFT_CENTER,
        strings.tagline,
        16.,
        MUTED,
    );
    let badge = rect(l.review.right() - 178., y - 17., 178., 34.);
    p.rect_filled(badge, 17., MINT);
    let lock = pos2(badge.left() + 21., y);
    p.rect_stroke(
        Rect::from_center_size(lock - vec2(0., 3.), vec2(8., 10.)),
        4.,
        (1.6, TEAL),
        StrokeKind::Inside,
    );
    p.rect(
        Rect::from_center_size(lock + vec2(0., 3.), vec2(13., 10.)),
        2.,
        MINT,
        (1.6, TEAL),
        StrokeKind::Inside,
    );
    label(
        p,
        badge.center() + vec2(10., 0.),
        Align2::CENTER_CENTER,
        strings.processed_locally,
        15.,
        TEAL,
    );
    for (area, n, title) in [
        (l.capture, 1, strings.capture_title),
        (l.review, 2, strings.review_title),
        (l.output, 3, strings.barcode_title),
    ] {
        p.rect(area, 16., WHITE, (1., LINE), StrokeKind::Inside);
        let center = area.left_top() + vec2(32., 29.);
        p.circle_filled(center, 14., MINT);
        label(p, center, Align2::CENTER_CENTER, n, 16., TEAL);
        label(
            p,
            center + vec2(25., 0.),
            Align2::LEFT_CENTER,
            title,
            21.,
            INK,
        );
    }
    let (status, bg, fg) = match &state.source {
        Source::Idle => (strings.status_standby.to_owned(), SOFT, MUTED),
        Source::Error(_) => (strings.status_no_signal.into(), CREAM, AMBER),
        Source::Live(cam) if cam.count == 0 => (strings.status_connecting.into(), SOFT, MUTED),
        Source::Live(cam) if cam.count > 1 => (
            strings.live_with_camera_count(usize::from(cam.index) + 1, usize::from(cam.count)),
            MINT,
            TEAL,
        ),
        Source::Live(_) => (strings.status_live.into(), MINT, TEAL),
        Source::Still { example: true } => (strings.status_sample.into(), SOFT, MUTED),
        Source::Still { example: false } => (strings.status_captured.into(), MINT, TEAL),
    };
    for (area, name, bg, fg) in [
        (l.capture, status.as_str(), bg, fg),
        (l.output, symbology_tag, SOFT, MUTED),
    ] {
        let tag = rect(area.right() - 126., area.top() + 16., 108., 26.);
        p.rect_filled(tag, 13., bg);
        label(p, tag.center(), Align2::CENTER_CENTER, name, 14., fg);
    }
}

fn corners(p: &Painter, area: Rect) {
    let n = 18_f32.min(area.height() / 3.).min(area.width() / 3.);
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            let corner = area.center() + area.size() * vec2(x, y) * 0.5;
            p.line_segment([corner, corner - vec2(n * x, 0.)], (2.5, AQUA));
            p.line_segment([corner, corner - vec2(0., n * y)], (2.5, AQUA));
        }
    }
}

fn quality_text(verdict: QualityVerdict, strings: &Strings) -> &'static str {
    match verdict {
        QualityVerdict::Ready => strings.quality_ready,
        QualityVerdict::TooDark => strings.quality_too_dark,
        QualityVerdict::TooBrightOrGlare => strings.quality_too_bright_or_glare,
        QualityVerdict::Blurry => strings.quality_blurry,
        QualityVerdict::LowContrast => strings.quality_low_contrast,
    }
}

fn camera_notice(state: &Source, strings: &Strings) -> (&'static str, &'static str) {
    match state {
        Source::Live(_) => (
            strings.camera_starting_title,
            strings.camera_starting_detail,
        ),
        Source::Error(Problem::Missing) => {
            (strings.camera_missing_title, strings.camera_missing_detail)
        }
        Source::Error(Problem::Denied) => {
            (strings.camera_denied_title, strings.camera_denied_detail)
        }
        Source::Error(Problem::Format) => {
            (strings.camera_format_title, strings.camera_format_detail)
        }
        Source::Error(Problem::Disconnected) => (
            strings.camera_disconnected_title,
            strings.camera_disconnected_detail,
        ),
        Source::Error(Problem::Timeout) => {
            (strings.camera_timeout_title, strings.camera_timeout_detail)
        }
        Source::Error(Problem::Unavailable) => (
            strings.camera_unavailable_title,
            strings.camera_unavailable_detail,
        ),
        _ => (strings.camera_off_title, strings.camera_off_detail),
    }
}

pub fn preview(
    p: &Painter,
    area: Rect,
    state: &Workflow,
    texture: Option<&TextureHandle>,
    strings: &Strings,
) {
    p.rect_filled(area, 11., Color32::from_rgb(18, 43, 56));
    if let (Some(frame), Some(texture)) = (&state.frame, texture) {
        let ratio = area.shrink(4.).size() / texture.resolution_vec2();
        let size = texture.resolution_vec2() * ratio.x.min(ratio.y);
        let image = Rect::from_center_size(area.center(), size);
        p.image(
            texture.id(),
            image,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            WHITE,
        );
        // Adjustable-crop API at its defaults; identical to `region()`.
        let crop = frame
            .region_with(DEFAULT_MARGIN_X, DEFAULT_MARGIN_Y)
            .unwrap_or_else(|| frame.region());
        corners(
            p,
            image.shrink2(size * vec2(crop.x as f32, crop.y as f32) / texture.resolution_vec2()),
        );
        if state.active()
            && let Some(quality) = &state.quality
        {
            let text = quality_text(quality.verdict, strings);
            let galley = p.layout(
                text.into(),
                FontId::proportional(13.),
                WHITE,
                area.width() - 24.,
            );
            let origin = pos2(area.left() + 10., area.bottom() - galley.size().y - 10.);
            p.rect_filled(
                Rect::from_min_size(origin - vec2(6., 3.), galley.size() + vec2(12., 6.)),
                6.,
                Color32::from_rgb(18, 43, 56),
            );
            p.galley(origin, galley, WHITE);
        }
        return;
    }
    corners(p, area.shrink(19.));
    let center = area.center();
    let icon = center - vec2(0., 37.);
    if matches!(state.source, Source::Error(_)) {
        let amber = Color32::from_rgb(255, 204, 136);
        p.circle_stroke(icon, 17., (2., amber));
        label(p, icon, Align2::CENTER_CENTER, "!", 22., amber);
    } else {
        p.rect_stroke(
            Rect::from_center_size(icon, vec2(40., 28.)),
            5.,
            (2., AQUA),
            StrokeKind::Inside,
        );
        p.circle_stroke(icon, 7.5, (2., AQUA));
        p.line_segment([icon - vec2(7., 17.), icon + vec2(7., -17.)], (2., AQUA));
    }
    let (title, detail) = camera_notice(&state.source, strings);
    label(p, center, Align2::CENTER_CENTER, title, 20., WHITE);
    let galley = p.layout(
        detail.into(),
        FontId::proportional(15.),
        LINE,
        area.width() - 64.,
    );
    p.galley(
        pos2(center.x - galley.size().x / 2., center.y + 23.),
        galley,
        LINE,
    );
}

fn guidance(
    state: &Workflow,
    strings: &Strings,
    input_invalid: bool,
    has_code: bool,
) -> (String, bool) {
    if state.reading() {
        return (strings.guidance_reading.to_owned(), false);
    }
    if has_code || state.editor.code.is_some() {
        return (strings.guidance_ready_to_scan.to_owned(), false);
    }
    match &state.editor.reading {
        Some(Reading::Agreed(_)) => (strings.guidance_compare_digits.to_owned(), false),
        Some(Reading::Uncertain(_)) => (strings.guidance_uncertain.to_owned(), true),
        Some(Reading::Empty) => (strings.guidance_no_digits.to_owned(), true),
        Some(Reading::Ambiguous | Reading::Conflict(_, _)) => {
            (strings.guidance_ambiguous.to_owned(), true)
        }
        Some(Reading::Unavailable) => (strings.guidance_ocr_unavailable.to_owned(), true),
        Some(Reading::Failed) => (strings.guidance_read_failed.to_owned(), true),
        Some(Reading::Clipped) => (strings.guidance_clipped.to_owned(), true),
        None if input_invalid => match state.editor.validate() {
            Err(Invalid::TooLong) => (strings.too_long_message(MAX_DIGITS), true),
            Err(Invalid::Characters) => (strings.guidance_digits_only.to_owned(), true),
            _ => (strings.guidance_invalid_input.to_owned(), true),
        },
        None if state.active() => (strings.guidance_center_digits.to_owned(), false),
        None if state.editor.text.is_empty() => {
            (strings.guidance_capture_or_type.to_owned(), false)
        }
        None => (strings.guidance_check_then_generate.to_owned(), false),
    }
}

pub fn review(
    p: &Painter,
    layout: &Layout,
    state: &Workflow,
    focus: bool,
    strings: &Strings,
    input_invalid: bool,
    has_code: bool,
) {
    let field = layout.field;
    let editor = &state.editor;
    let invalid = input_invalid;
    let accent = if invalid {
        AMBER
    } else if focus {
        TEAL
    } else {
        Color32::from_rgb(160, 183, 197)
    };
    p.rect_stroke(
        field,
        9.,
        (if focus { 2. } else { 1. }, accent),
        StrokeKind::Inside,
    );
    label(
        p,
        field.left_top() - vec2(0., 18.),
        Align2::LEFT_CENTER,
        strings.number_label,
        16.,
        INK,
    );
    let count = editor.text.chars().count();
    label(
        p,
        field.right_top() - vec2(0., 18.),
        Align2::RIGHT_CENTER,
        strings.digit_counter(count, MAX_DIGITS),
        15.,
        if invalid { AMBER } else { MUTED },
    );
    let area = layout.hint;
    let (message, warn) = guidance(state, strings, input_invalid, has_code);
    let (bg, fg) = if warn {
        (CREAM, AMBER)
    } else {
        (
            Color32::from_rgb(238, 247, 247),
            Color32::from_rgb(40, 88, 99),
        )
    };
    p.rect_filled(area, 10., bg);
    if let Some(Reading::Conflict(a, b)) = &editor.reading {
        label(
            p,
            area.center() - vec2(0., 23.),
            Align2::CENTER_CENTER,
            strings.readings_differ,
            15.,
            fg,
        );
        let size = ((area.width() - 20.) / (0.63 * a.as_str().len().max(b.as_str().len()) as f32))
            .min(16.);
        for (offset, value) in [(0., a), (21., b)] {
            p.text(
                area.center() + vec2(0., offset),
                Align2::CENTER_CENTER,
                value.as_str(),
                FontId::monospace(size),
                fg,
            );
        }
    } else if count > 16 && !invalid && !has_code && editor.code.is_none() {
        let title = if warn {
            strings.uncertain_verify_all
        } else {
            strings.review_all_digits
        };
        label(
            p,
            area.center() - vec2(0., 23.),
            Align2::CENTER_CENTER,
            title,
            15.,
            fg,
        );
        for (i, chunk) in editor.text.as_bytes().chunks(24).enumerate() {
            if let Ok(line) = std::str::from_utf8(chunk) {
                p.text(
                    area.center() + vec2(0., i as f32 * 21.),
                    Align2::CENTER_CENTER,
                    line,
                    FontId::monospace(17.),
                    fg,
                );
            }
        }
    } else {
        let font = FontId::proportional(if area.height() < 95. { 14.5 } else { 16. });
        let galley = p.layout(message, font, fg, area.width() - 56.);
        let origin = pos2(area.left() + 40., area.center().y - galley.size().y * 0.5);
        let icon = origin + vec2(-19., 10.);
        p.circle_stroke(icon, 8., (1.3, fg));
        label(
            p,
            icon,
            Align2::CENTER_CENTER,
            if warn { "!" } else { "i" },
            13.,
            fg,
        );
        p.galley(origin, galley, fg);
    }
}

pub fn empty_code(p: &Painter, area: Rect, strings: &Strings) {
    let pos = area.center();
    for (i, w) in [
        (-22., 3.),
        (-16., 5.),
        (-7., 2.),
        (-2., 4.),
        (6., 2.),
        (12., 6.),
        (21., 2.),
    ] {
        p.rect_filled(
            rect(pos.x + i, pos.y - 24., w, 28.),
            1.,
            Color32::from_rgb(142, 164, 176),
        );
    }
    label(
        p,
        pos + vec2(0., 30.),
        Align2::CENTER_CENTER,
        strings.barcode_placeholder,
        17.,
        MUTED,
    );
}
