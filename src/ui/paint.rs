use super::layout::{Layout, rect};
use crate::{
    camera::Problem,
    number::{Invalid, MAX_DIGITS},
    ocr::Reading,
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

pub fn header(p: &Painter, screen: Rect, l: &Layout, state: &Workflow) {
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
        "WebcamBarcode",
        FontId::proportional(28.),
        INK,
    );
    p.rect_filled(rect(brand.right() + 18., y - 11., 1., 22.), 0., LINE);
    label(
        p,
        pos2(brand.right() + 36., y),
        Align2::LEFT_CENTER,
        "From paper to barcode",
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
        "Processed locally",
        15.,
        TEAL,
    );
    for (area, n, title) in [
        (l.capture, 1, "Capture"),
        (l.review, 2, "Review the number"),
        (l.output, 3, "Barcode"),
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
        Source::Idle => ("Standby".to_owned(), SOFT, MUTED),
        Source::Error(_) => ("No signal".into(), CREAM, AMBER),
        Source::Live(cam) if cam.count == 0 => ("Connecting".into(), SOFT, MUTED),
        Source::Live(cam) if cam.count > 1 => {
            (format!("Live  {}/{}", cam.index + 1, cam.count), MINT, TEAL)
        }
        Source::Live(_) => ("Live".into(), MINT, TEAL),
        Source::Still { example: true } => ("Sample".into(), SOFT, MUTED),
        Source::Still { example: false } => ("Captured".into(), MINT, TEAL),
    };
    for (area, name, bg, fg) in [
        (l.capture, status.as_str(), bg, fg),
        (l.output, "CODE 128", SOFT, MUTED),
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

fn camera_notice(state: &Source) -> (&'static str, &'static str) {
    match state {
        Source::Live(_) => (
            "Starting camera",
            "Waiting for a frame. Allow camera access if prompted.",
        ),
        Source::Error(Problem::Missing) => ("No camera found", "Connect a webcam and click Retry."),
        Source::Error(Problem::Denied) => (
            "Camera access denied",
            "Allow camera access in your system settings, then click Retry.",
        ),
        Source::Error(Problem::Format) => (
            "Unsupported video format",
            "Try a camera with a standard 720p or 480p video mode.",
        ),
        Source::Error(Problem::Disconnected) => (
            "Camera disconnected",
            "Reconnect the camera and click Retry.",
        ),
        Source::Error(Problem::Timeout) => (
            "Camera timed out",
            "Check the connection and camera permissions.",
        ),
        Source::Error(Problem::Unavailable) => (
            "Could not open camera",
            "Close other camera apps and check permissions.",
        ),
        _ => ("Camera off", "Open the camera or try the sample."),
    }
}

pub fn preview(p: &Painter, area: Rect, state: &Workflow, texture: Option<&TextureHandle>) {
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
        let crop = frame.region();
        corners(
            p,
            image.shrink2(size * vec2(crop.x as f32, crop.y as f32) / texture.resolution_vec2()),
        );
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
    let (title, detail) = camera_notice(&state.source);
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

fn guidance(state: &Workflow) -> (&'static str, bool) {
    if state.reading() {
        return ("Reading digits on this device…", false);
    }
    if state.editor.code.is_some() {
        return (
            "Ready to scan. Editing the number removes this barcode.",
            false,
        );
    }
    match &state.editor.reading {
        Some(Reading::Agreed(_)) => (
            "Compare every digit with the image and correct any mistakes.",
            false,
        ),
        Some(Reading::Uncertain(_)) => (
            "Uncertain reading. Verify every digit before generating.",
            true,
        ),
        Some(Reading::Empty) => (
            "No digits found. Move closer, improve the lighting or type the number.",
            true,
        ),
        Some(Reading::Ambiguous | Reading::Conflict(_, _)) => (
            "Ambiguous reading. Frame one line of digits or type the number.",
            true,
        ),
        Some(Reading::Unavailable) => (
            "Local OCR unavailable. Type the number or try a clearer capture.",
            true,
        ),
        Some(Reading::Failed) => (
            "Could not read the image. Try again or type the number.",
            true,
        ),
        None => match state.editor.validate() {
            Err(Invalid::Characters) => (
                "Use digits 0–9 only. Remove any signs, spaces or line breaks.",
                true,
            ),
            Err(Invalid::TooLong) => (
                "Too long. Replace the entire value with up to 48 digits.",
                true,
            ),
            _ if state.active() => (
                "Center one line of digits inside the guides and click Capture.",
                false,
            ),
            Err(Invalid::Empty) => (
                "Capture a printed number or type it here. Leading zeros are preserved.",
                false,
            ),
            Ok(_) => ("Check the digits, then click Generate barcode.", false),
        },
    }
}

pub fn review(p: &Painter, layout: &Layout, state: &Workflow, focus: bool) {
    let field = layout.field;
    let editor = &state.editor;
    let invalid = matches!(
        editor.validate(),
        Err(Invalid::Characters | Invalid::TooLong)
    );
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
        "Number",
        16.,
        INK,
    );
    let count = editor.text.chars().count();
    label(
        p,
        field.right_top() - vec2(0., 18.),
        Align2::RIGHT_CENTER,
        format!("{count} / {MAX_DIGITS}"),
        15.,
        if invalid { AMBER } else { MUTED },
    );
    let area = layout.hint;
    let (message, warn) = guidance(state);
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
            "Readings differ. Enter the number.",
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
    } else if count > 16 && !invalid && editor.code.is_none() {
        let title = if warn {
            "Uncertain reading. Verify all digits."
        } else {
            "Review all digits"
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
        let galley = p.layout(message.to_owned(), font, fg, area.width() - 56.);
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

pub fn empty_code(p: &Painter, area: Rect) {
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
        "Your barcode will appear here.",
        17.,
        MUTED,
    );
}
