mod layout;
mod paint;

use crate::{
    barcode::Barcode,
    number::MAX_DIGITS,
    sheet,
    workflow::{Source, Update, Workflow},
};
use eframe::egui::{self, *};
use layout::{Layout, MINIMUM};
use paint::{INK, WHITE, button};
use std::time::Duration;

struct CodeTexture {
    width: usize,
    number: String,
    texture: TextureHandle,
}

#[derive(Default)]
struct App {
    state: Workflow,
    preview: Option<TextureHandle>,
    barcode: Option<CodeTexture>,
    focus: bool,
    input_id: u64,
}

fn icon() -> IconData {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let bar = (15..49).contains(&y)
                && matches!(x, 14..=16 | 21..=26 | 31..=33 | 39..=40 | 46..=50);
            rgba.extend_from_slice(if bar {
                &[255, 255, 255, 255]
            } else {
                &[0, 115, 104, 255]
            });
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("WebcamBarcode")
            .with_inner_size([1040., 740.])
            .with_min_inner_size(MINIMUM)
            .with_app_id("WebcamBarcode")
            .with_icon(icon()),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "WebcamBarcode",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(Theme::Light);
            Ok(Box::new(App {
                focus: true,
                ..App::default()
            }))
        }),
    )
}

impl App {
    fn update_preview(&mut self, ctx: &Context) {
        let Some(frame) = &self.state.frame else {
            self.preview = None;
            return;
        };
        let image = ColorImage::from_gray(
            [frame.width() as usize, frame.height() as usize],
            frame.pixels(),
        );
        match &mut self.preview {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => self.preview = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
        }
    }

    fn reset_input(&mut self, ctx: &Context) {
        let old = Id::unique(("digits", self.input_id));
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(old));
        self.input_id = self.input_id.wrapping_add(1);
        self.focus = true;
    }

    fn capture_controls(&mut self, ui: &mut Ui, l: &Layout) {
        let active = self.state.active();
        let label = match self.state.source {
            Source::Idle => "Open camera",
            Source::Error(_) => "Retry",
            Source::Live(_) => "Stop",
            Source::Still { .. } => "New capture",
        };
        if button(ui, l.buttons[0], label, true, !active) {
            if active {
                self.state.stop();
            } else {
                self.state.open();
            }
            self.preview = None;
            ui.ctx().request_repaint();
        }
        if self.state.can_try_next() {
            if button(ui, l.buttons[1], "Try next", true, false) {
                self.state.next_camera();
                ui.ctx().request_repaint();
            }
        } else if button(ui, l.buttons[1], "Capture", self.state.can_capture(), true) {
            self.state.capture();
            self.reset_input(ui.ctx());
            ui.ctx().request_repaint();
        }
        let switch = matches!(&self.state.source, Source::Live(camera) if camera.count > 1);
        if button(
            ui,
            l.buttons[2],
            if switch { "Switch" } else { "Sample" },
            !self.state.reading() && (!self.state.active() || switch),
            false,
        ) {
            if switch {
                self.state.next_camera();
                self.preview = None;
            } else if let Some(frame) = sheet::sample("0012345678") {
                self.state.example(frame);
                self.update_preview(ui.ctx());
                self.reset_input(ui.ctx());
            }
            ui.ctx().request_repaint();
        }
    }

    fn editor(&mut self, ui: &mut Ui, l: &Layout) {
        let id = Id::unique(("digits", self.input_id));
        if self.focus {
            ui.memory_mut(|m| m.request_focus(id));
            self.focus = false;
        }
        // One extra character keeps oversized pastes invalid even if egui
        // truncates the rest. Edits cancel any recognition still in flight.
        let mut value = self.state.editor.text.clone();
        let input = l.field.shrink2(vec2(13., 8.));
        let response = ui.place(
            input,
            TextEdit::singleline(&mut value)
                .id(id)
                .font(FontId::monospace(24.))
                .frame(egui::Frame::NONE)
                .desired_width(input.width())
                .align(Align2::LEFT_CENTER)
                .char_limit(MAX_DIGITS + 1)
                .text_color(INK),
        );
        if response.changed() {
            self.state.edit(value);
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let enabled = !self.state.reading() && self.state.editor.validate().is_ok();
        if (button(ui, l.buttons[3], "Generate barcode", enabled, true) || enter) && enabled {
            if self.state.active() {
                self.state.stop();
                self.preview = None;
            }
            self.state.editor.generate();
            ui.ctx().request_repaint();
        }
        let clear =
            !self.state.editor.text.is_empty() || !matches!(self.state.source, Source::Idle);
        if button(ui, l.buttons[4], "Clear", clear, false) {
            self.state = Workflow::default();
            self.preview = None;
            self.barcode = None;
            self.reset_input(ui.ctx());
            ui.ctx().request_repaint();
        }
        paint::review(ui.painter(), l, &self.state, response.has_focus());
    }

    fn output(&mut self, ui: &Ui, l: &Layout) {
        let Some(code) = &self.state.editor.code else {
            self.barcode = None;
            paint::empty_code(ui.painter(), l.bars);
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let pixels = (l.bars.width() * ppp).floor() as usize;
        if self
            .barcode
            .as_ref()
            .is_none_or(|b| b.width != pixels || b.number != code.number.as_str())
        {
            let Some(row) = barcode_row(code, pixels) else {
                paint::label(
                    ui.painter(),
                    l.bars.center(),
                    Align2::CENTER_CENTER,
                    "Enlarge the window to see the full barcode.",
                    16.,
                    paint::AMBER,
                );
                self.barcode = None;
                return;
            };
            self.barcode = Some(CodeTexture {
                width: pixels,
                number: code.number.as_str().to_owned(),
                texture: ui
                    .ctx()
                    .load_texture("barcode", row, TextureOptions::NEAREST),
            });
        }
        // A one-row, nearest-filtered texture avoids anti-aliased edges
        // on fractional display scales. Both ends land on physical pixels.
        if let Some(rendered) = &self.barcode {
            let origin = (l.bars.min * ppp).round() / ppp;
            let area = Rect::from_min_size(origin, vec2(pixels as f32 / ppp, l.bars.height()));
            ui.painter().image(
                rendered.texture.id(),
                area,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                WHITE,
            );
            ui.painter().text(
                l.bars.center_bottom() + vec2(0., 20.),
                Align2::CENTER_CENTER,
                code.number.as_str(),
                FontId::monospace(20.),
                Color32::BLACK,
            );
        }
    }
}

fn barcode_row(code: &Barcode, width: usize) -> Option<ColorImage> {
    let bars = code.bars(i32::try_from(width).ok()?)?;
    let mut line = vec![255u8; width];
    for (left, right) in bars {
        line[left as usize..right as usize].fill(0);
    }
    Some(ColorImage::from_gray([width, 1], &line))
}

impl App {
    fn poll(&mut self, ctx: &Context) {
        if self.state.active() && ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.state.stop();
            self.preview = None;
        }
        match self.state.tick() {
            Update::Text => self.reset_input(ctx),
            Update::Video | Update::Status => self.update_preview(ctx),
            Update::None => (),
        }
        if self.state.active() || self.state.reading() {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        let screen = ui.max_rect();
        // Keyboard zoom or a tiling window manager can bypass the native minimum.
        // Never show a partial code or leave the camera running without controls.
        if screen.width() < MINIMUM[0] - 1. || screen.height() < MINIMUM[1] - 1. {
            if self.state.active() {
                self.state.stop();
                self.preview = None;
            }
            self.barcode = None;
            ui.painter().rect_filled(screen, 0., WHITE);
            let message = ui.painter().layout(
                "Enlarge the window or reduce the zoom to continue.".into(),
                FontId::proportional(16.),
                INK,
                (screen.width() - 32.).max(1.),
            );
            let center = screen.center();
            ui.painter()
                .galley(center - message.size() * 0.5 - vec2(0., 28.), message, INK);
            let reset = Rect::from_center_size(center + vec2(0., 30.), vec2(160., 40.));
            if button(ui, reset, "Reset zoom", true, true) {
                ui.ctx().set_zoom_factor(1.);
            }
            return;
        }
        let layout = Layout::new(screen);
        paint::header(ui.painter(), screen, &layout, &self.state);
        self.capture_controls(ui, &layout);
        self.editor(ui, &layout);
        paint::preview(
            ui.painter(),
            layout.preview,
            &self.state,
            self.preview.as_ref(),
        );
        self.output(ui, &layout);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

#[cfg(test)]
mod tests;
