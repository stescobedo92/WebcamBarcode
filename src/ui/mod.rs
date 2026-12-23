mod layout;
mod paint;

use crate::{
    barcode::Barcode,
    batch,
    dispatch::{self, DispatchRecord, Target},
    export::{self, SvgOptions},
    history::{RecordOutcome, SessionHistory},
    i18n::{Lang, Strings},
    input_file,
    metrics::MetricEvent,
    number::{Digits, MAX_DIGITS},
    output,
    profile::{ProfileError, ValidationProfile},
    settings::{Language, Settings, SymbologyChoice},
    sheet,
    shortcuts::{self, Command, ShortcutContext},
    symbology,
    workflow::{Source, Update, Workflow},
};
use eframe::egui::{self, *};
use layout::{Layout, MINIMUM};
use paint::{INK, WHITE, button};
use std::{
    io::Read as _,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

struct CodeTexture {
    width: usize,
    number: String,
    kind: &'static str,
    texture: TextureHandle,
}

/// One generated code in any supported symbology.
struct Generated {
    /// Text the receiving system should end up with.
    value: String,
    /// Human-readable text under the bars.
    label: String,
    modules: Vec<bool>,
    symbology: &'static str,
    history_value: Option<Digits>,
}

struct App {
    state: Workflow,
    preview: Option<TextureHandle>,
    barcode: Option<CodeTexture>,
    focus: bool,
    input_id: u64,
    settings: Settings,
    strings: Strings,
    profile: ValidationProfile,
    history: SessionHistory,
    generated: Option<Generated>,
    notice: Option<String>,
    recall: usize,
    editor_focused: bool,
    pending_type: Option<(Instant, String)>,
    dispatch_rx: Option<Receiver<Result<(), String>>>,
}

impl Default for App {
    /// In-memory defaults only: no settings file is read here, so tests
    /// and first runs behave exactly like the original app.
    fn default() -> Self {
        Self {
            state: Workflow::default(),
            preview: None,
            barcode: None,
            focus: false,
            input_id: 0,
            settings: Settings::default(),
            strings: Lang::En.strings(),
            profile: ValidationProfile::generic(),
            history: SessionHistory::new(),
            generated: None,
            notice: None,
            recall: 0,
            editor_focused: false,
            pending_type: None,
            dispatch_rx: None,
        }
    }
}

fn symbology_display(choice: SymbologyChoice) -> &'static str {
    match choice {
        SymbologyChoice::Code128Numeric => "CODE 128",
        SymbologyChoice::Code128B => "CODE 128 B",
        SymbologyChoice::Ean13 => "EAN-13",
        SymbologyChoice::Code39 => "CODE 39",
        SymbologyChoice::Gs1Gtin14 => "GS1-128",
    }
}

fn next_symbology(choice: SymbologyChoice) -> SymbologyChoice {
    const ORDER: [SymbologyChoice; 5] = [
        SymbologyChoice::Code128Numeric,
        SymbologyChoice::Code128B,
        SymbologyChoice::Ean13,
        SymbologyChoice::Code39,
        SymbologyChoice::Gs1Gtin14,
    ];
    let index = ORDER.iter().position(|&item| item == choice).unwrap_or(0);
    ORDER[(index + 1) % ORDER.len()]
}

fn builtin_profiles() -> Vec<ValidationProfile> {
    let mut profiles = vec![ValidationProfile::generic(), ValidationProfile::ean13()];
    if let Ok(profile) = ValidationProfile::fixed(10) {
        profiles.push(profile);
    }
    if let Ok(profile) = ValidationProfile::fixed(8) {
        profiles.push(profile);
    }
    profiles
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
            Ok(Box::new(App::load_initial()))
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

    fn load_initial() -> Self {
        let mut app = App {
            focus: true,
            ..App::default()
        };
        if let Some(path) = crate::settings::default_path() {
            match Settings::load_from(&path) {
                Ok(settings) => app.apply_settings(settings),
                Err(error) => {
                    app.notice = Some(app.strings.operation_failed(&error.to_string()));
                }
            }
        }
        app
    }

    fn apply_settings(&mut self, settings: Settings) {
        let lang = Lang::from_code(settings.language.token()).unwrap_or_default();
        self.strings = lang.strings();
        self.state.set_camera_index(settings.camera_index);
        self.state.auto.set_enabled(settings.auto_continuous);
        self.profile = settings
            .profile
            .as_deref()
            .and_then(|line| ValidationProfile::from_line(line).ok())
            .unwrap_or_else(ValidationProfile::generic);
        self.settings = settings;
    }

    fn save_settings(&mut self) {
        let Some(path) = crate::settings::default_path() else {
            return;
        };
        if let Err(error) = self.settings.save_to(&path) {
            self.notice = Some(self.strings.operation_failed(&error.to_string()));
        }
    }

    fn fail(&mut self, message: String) {
        self.generated = None;
        self.state.editor.code = None;
        self.notice = Some(self.strings.operation_failed(&message));
    }

    fn profile_error_text(&self, error: &ProfileError) -> String {
        match error {
            ProfileError::WrongLength { expected, got } => {
                self.strings.expected_digit_count(*expected, *got)
            }
            ProfileError::WrongPrefix => self.strings.wrong_prefix.to_owned(),
            ProfileError::BadCheckDigit => self.strings.check_digit_mismatch.to_owned(),
            ProfileError::TooShortForCheck { got } => self.strings.check_digit_too_short(*got),
            other => other.to_string(),
        }
    }

    fn build_generated(&mut self) -> Result<Generated, String> {
        let text = self.state.editor.text.clone();
        match self.settings.symbology {
            SymbologyChoice::Code128Numeric => {
                let digits = Digits::parse(&text)
                    .map_err(|_| self.strings.guidance_invalid_input.to_owned())?;
                self.profile
                    .validate(&digits)
                    .map_err(|error| self.profile_error_text(&error))?;
                self.state.editor.generate();
                let code = self
                    .state
                    .editor
                    .code
                    .as_ref()
                    .ok_or_else(|| self.strings.guidance_invalid_input.to_owned())?;
                Ok(Generated {
                    value: digits.as_str().to_owned(),
                    label: digits.as_str().to_owned(),
                    modules: code.modules().to_vec(),
                    symbology: "Code128",
                    history_value: Some(digits),
                })
            }
            SymbologyChoice::Code128B => {
                let value = symbology::CodeText::parse(&text).map_err(|error| error.to_string())?;
                Ok(Generated {
                    value: text.clone(),
                    label: text,
                    modules: symbology::encode_code128_b(&value),
                    symbology: "Code128B",
                    history_value: None,
                })
            }
            SymbologyChoice::Ean13 => {
                let label = symbology::complete_ean13(&text).map_err(|error| error.to_string())?;
                Ok(Generated {
                    modules: symbology::encode_ean13(&text).map_err(|error| error.to_string())?,
                    value: label.clone(),
                    history_value: Digits::parse(&label).ok(),
                    label,
                    symbology: "EAN-13",
                })
            }
            SymbologyChoice::Code39 => Ok(Generated {
                modules: symbology::encode_code39(&text, false)
                    .map_err(|error| error.to_string())?,
                value: text.clone(),
                label: text,
                symbology: "Code39",
                history_value: None,
            }),
            SymbologyChoice::Gs1Gtin14 => {
                let element =
                    symbology::Gs1Element::gtin14(&text).map_err(|error| error.to_string())?;
                Ok(Generated {
                    modules: symbology::encode_gs1_128(std::slice::from_ref(&element))
                        .map_err(|error| error.to_string())?,
                    label: format!("(01){text}"),
                    history_value: Digits::parse(&text).ok(),
                    value: text,
                    symbology: "GS1-128",
                })
            }
        }
    }

    fn input_valid(&self) -> bool {
        let text = &self.state.editor.text;
        match self.settings.symbology {
            SymbologyChoice::Code128Numeric => Digits::parse(text)
                .map(|digits| self.profile.validate(&digits).is_ok())
                .unwrap_or(false),
            SymbologyChoice::Code128B => symbology::CodeText::parse(text).is_ok(),
            SymbologyChoice::Ean13 => symbology::complete_ean13(text).is_ok(),
            SymbologyChoice::Code39 => symbology::encode_code39(text, false).is_ok(),
            SymbologyChoice::Gs1Gtin14 => symbology::Gs1Element::gtin14(text).is_ok(),
        }
    }

    fn start_dispatch(&mut self, generated: &Generated) {
        let mut targets = Vec::new();
        if let Some(path) = &self.settings.dispatch_csv {
            targets.push(Target::csv(path.clone()));
        }
        if let Some(url) = &self.settings.dispatch_url {
            match Target::http(url.clone()) {
                Ok(target) => targets.push(target),
                Err(error) => {
                    self.state.metrics.record(MetricEvent::DispatchFailed);
                    self.notice = Some(self.strings.operation_failed(&error.to_string()));
                    return;
                }
            }
        }
        if targets.is_empty() {
            return;
        }
        let record = DispatchRecord::new(
            generated.value.clone(),
            generated.symbology.to_owned(),
            self.state.metrics.total_generated(),
            dispatch::now_unix_secs(),
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        self.dispatch_rx = Some(receiver);
        // Network and file delivery never block the UI thread.
        let _ = std::thread::Builder::new()
            .name("dispatch".into())
            .spawn(move || {
                let mut result = Ok(());
                for target in &targets {
                    if let Err(error) = dispatch::dispatch(target, &record, Duration::from_secs(3))
                    {
                        result = Err(error.to_string());
                        break;
                    }
                }
                let _ = sender.send(result);
            });
    }

    fn do_generate(&mut self, ctx: &Context) {
        if self.state.reading() || !self.input_valid() {
            if !self.state.reading()
                && let Err(message) = self.build_generated()
            {
                self.fail(message);
            }
            return;
        }
        if self.state.active() {
            self.state.stop();
            self.preview = None;
        }
        let generated = match self.build_generated() {
            Ok(generated) => generated,
            Err(message) => {
                self.fail(message);
                return;
            }
        };
        self.state.metrics.record(MetricEvent::Generated);
        if let Some(value) = &generated.history_value
            && let RecordOutcome::Duplicate { count } = self.history.record(value)
        {
            self.state.metrics.record(MetricEvent::DuplicateGenerated);
            self.notice = Some(self.strings.duplicate_value(value.as_str(), count));
        }
        if self.settings.auto_copy {
            ctx.copy_text(generated.value.clone());
        }
        self.start_dispatch(&generated);
        self.generated = Some(generated);
        self.recall = 0;
        ctx.request_repaint();
    }

    fn export_dir(&self) -> PathBuf {
        self.settings
            .export_dir
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn save_label(&mut self) {
        let Some(generated) = &self.generated else {
            return;
        };
        let modules = generated.modules.clone();
        let label = generated.label.clone();
        let mut stem: String = generated
            .value
            .chars()
            .take(48)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if stem.is_empty() {
            stem.push_str("label");
        }
        let dir = self.export_dir();
        let svg_path = dir.join(format!("{stem}.svg"));
        let png_path = dir.join(format!("{stem}.png"));
        let result = std::fs::create_dir_all(&dir)
            .map_err(|error| error.to_string())
            .and_then(|()| {
                export::save_svg(&svg_path, &modules, &label, SvgOptions::default())
                    .map_err(|error| error.to_string())
            })
            .and_then(|()| {
                let ppm = export::px_per_module(modules.len(), 50.0, 300.0)
                    .map_err(|error| error.to_string())?;
                export::save_png(&png_path, &modules, ppm, 200).map_err(|error| error.to_string())
            });
        match result {
            Ok(()) => {
                self.state.metrics.record(MetricEvent::Exported);
                let file = svg_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notice = Some(self.strings.saved_label(&file));
            }
            Err(message) => {
                self.notice = Some(self.strings.operation_failed(&message));
            }
        }
    }

    fn run_command(&mut self, command: Command, ctx: &Context) {
        match command {
            Command::Capture => {
                if self.state.can_capture() {
                    self.generated = None;
                    self.state.capture();
                    self.reset_input(ctx);
                }
            }
            Command::Generate => self.do_generate(ctx),
            Command::ClearEditor => {
                self.generated = None;
                self.state.edit(String::new());
            }
            Command::NewCapture => {
                self.generated = None;
                self.state.open();
                self.preview = None;
            }
            Command::CopyValue => {
                if let Some(generated) = &self.generated {
                    ctx.copy_text(generated.value.clone());
                    self.notice = Some(self.strings.notice_copied.to_owned());
                }
            }
            Command::TypeValue => {
                if let Some(generated) = &self.generated {
                    // Give the operator time to focus the receiving app;
                    // typing immediately would land in this window.
                    self.pending_type = Some((
                        Instant::now() + Duration::from_secs(3),
                        generated.value.clone(),
                    ));
                    self.notice = Some(self.strings.notice_typing_scheduled.to_owned());
                }
            }
            Command::SaveLabel => self.save_label(),
            Command::ToggleContinuous => {
                let enabled = !self.state.auto.is_enabled();
                self.state.auto.set_enabled(enabled);
                self.settings.auto_continuous = enabled;
                self.save_settings();
                self.notice = Some(
                    if enabled {
                        self.strings.notice_continuous_on
                    } else {
                        self.strings.notice_continuous_off
                    }
                    .to_owned(),
                );
            }
            Command::CycleProfile => {
                let profiles = builtin_profiles();
                let index = profiles
                    .iter()
                    .position(|profile| profile.name() == self.profile.name())
                    .unwrap_or(usize::MAX);
                let next = profiles
                    .into_iter()
                    .nth(index.wrapping_add(1))
                    .unwrap_or_else(ValidationProfile::generic);
                self.settings.profile = Some(next.to_line());
                self.notice = Some(self.strings.active_profile(next.name()));
                self.profile = next;
                self.generated = None;
                self.state.editor.code = None;
                self.save_settings();
            }
            Command::CycleSymbology => {
                self.settings.symbology = next_symbology(self.settings.symbology);
                self.generated = None;
                self.state.editor.code = None;
                self.notice = Some(
                    self.strings
                        .active_symbology(symbology_display(self.settings.symbology)),
                );
                self.save_settings();
            }
            Command::ToggleLanguage => {
                self.settings.language = match self.settings.language {
                    Language::En => Language::Es,
                    Language::Es => Language::En,
                };
                let lang = Lang::from_code(self.settings.language.token()).unwrap_or_default();
                self.strings = lang.strings();
                self.save_settings();
            }
            Command::RecallPrevious => {
                if let Some(entry) = self.history.get(self.recall) {
                    let value = entry.value.as_str().to_owned();
                    self.recall = (self.recall + 1) % self.history.len().max(1);
                    self.generated = None;
                    self.state.edit(value);
                    self.reset_input(ctx);
                }
            }
            Command::FocusEditor => self.focus = true,
        }
        ctx.request_repaint();
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        let letters: Vec<(Key, char)> = [
            (Key::A, 'a'),
            (Key::B, 'b'),
            (Key::C, 'c'),
            (Key::D, 'd'),
            (Key::E, 'e'),
            (Key::F, 'f'),
            (Key::G, 'g'),
            (Key::H, 'h'),
            (Key::I, 'i'),
            (Key::J, 'j'),
            (Key::K, 'k'),
            (Key::L, 'l'),
            (Key::M, 'm'),
            (Key::N, 'n'),
            (Key::O, 'o'),
            (Key::P, 'p'),
            (Key::Q, 'q'),
            (Key::R, 'r'),
            (Key::S, 's'),
            (Key::T, 't'),
            (Key::U, 'u'),
            (Key::V, 'v'),
            (Key::W, 'w'),
            (Key::X, 'x'),
            (Key::Y, 'y'),
            (Key::Z, 'z'),
        ]
        .into_iter()
        .collect();
        let context = ShortcutContext {
            editing_text: self.editor_focused,
            camera_live: self.state.active(),
            can_capture: self.state.can_capture(),
            has_code: self.generated.is_some(),
            has_text: !self.state.editor.text.is_empty(),
            history_non_empty: !self.history.is_empty(),
        };
        let mut candidates: Vec<(Key, shortcuts::Key)> = letters
            .iter()
            .filter_map(|(key, letter)| {
                shortcuts::Key::from_char(*letter).map(|mapped| (*key, mapped))
            })
            .collect();
        candidates.push((Key::Enter, shortcuts::Key::Enter));
        candidates.push((Key::ArrowUp, shortcuts::Key::ArrowUp));
        candidates.push((Key::ArrowDown, shortcuts::Key::ArrowDown));
        for (key, mapped) in candidates {
            let (pressed, modifiers) = ctx.input(|input| (input.key_pressed(key), input.modifiers));
            if !pressed {
                continue;
            }
            let chord =
                shortcuts::KeyChord::new(modifiers.command, modifiers.shift, modifiers.alt, mapped);
            if let Some(command) = shortcuts::resolve(chord, &context) {
                ctx.input_mut(|input| input.consume_key(modifiers, key));
                self.run_command(command, ctx);
                break;
            }
        }
    }

    fn handle_drop(&mut self, path: PathBuf, ctx: &Context) {
        let extension = path
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(extension.as_str(), "csv" | "txt" | "tsv") {
            let result = std::fs::File::open(&path)
                .map_err(|error| error.to_string())
                .and_then(|file| {
                    let mut bytes = Vec::new();
                    file.take((batch::MAX_INPUT_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)
                        .map_err(|error| error.to_string())?;
                    String::from_utf8(bytes).map_err(|error| error.to_string())
                })
                .and_then(|text| batch::parse_batch(&text).map_err(|error| error.to_string()));
            match result {
                Ok(parsed) => {
                    let dir = self.export_dir();
                    let mut saved = 0usize;
                    let mut failed = String::new();
                    for value in parsed.valid_values() {
                        let code = Barcode::new(value.clone());
                        let file = dir.join(format!("{}.svg", value.as_str()));
                        match std::fs::create_dir_all(&dir).and_then(|()| {
                            export::save_svg(
                                &file,
                                code.modules(),
                                value.as_str(),
                                SvgOptions::default(),
                            )
                            .map_err(std::io::Error::other)
                        }) {
                            Ok(()) => {
                                saved += 1;
                                self.state.metrics.record(MetricEvent::Exported);
                            }
                            Err(error) => failed = error.to_string(),
                        }
                    }
                    self.notice = Some(if failed.is_empty() {
                        self.strings.batch_done(saved, parsed.summary.invalid)
                    } else {
                        self.strings.operation_failed(&failed)
                    });
                }
                Err(message) => {
                    self.notice = Some(self.strings.operation_failed(&message));
                }
            }
            return;
        }
        match input_file::load_frame(&path) {
            Ok(frame) => {
                self.generated = None;
                self.state.load_still(frame);
                self.update_preview(ctx);
                self.reset_input(ctx);
            }
            Err(error) => {
                self.notice = Some(self.strings.operation_failed(&error.to_string()));
            }
        }
    }

    fn capture_controls(&mut self, ui: &mut Ui, l: &Layout) {
        let active = self.state.active();
        let label = match self.state.source {
            Source::Idle => self.strings.open_camera,
            Source::Error(_) => self.strings.retry,
            Source::Live(_) => self.strings.stop,
            Source::Still { .. } => self.strings.new_capture,
        };
        if button(ui, l.buttons[0], label, true, !active) {
            self.generated = None;
            if active {
                self.state.stop();
            } else {
                self.state.open();
            }
            self.preview = None;
            ui.ctx().request_repaint();
        }
        if self.state.can_try_next() {
            if button(ui, l.buttons[1], self.strings.try_next, true, false) {
                self.state.next_camera();
                ui.ctx().request_repaint();
            }
        } else if button(
            ui,
            l.buttons[1],
            self.strings.capture_button,
            self.state.can_capture(),
            true,
        ) {
            self.generated = None;
            self.state.capture();
            self.reset_input(ui.ctx());
            ui.ctx().request_repaint();
        }
        let switch = matches!(&self.state.source, Source::Live(camera) if camera.count > 1);
        if button(
            ui,
            l.buttons[2],
            if switch {
                self.strings.switch_camera
            } else {
                self.strings.sample_button
            },
            !self.state.reading() && (!self.state.active() || switch),
            false,
        ) {
            if switch {
                self.state.next_camera();
                self.preview = None;
            } else if let Some(frame) = sheet::sample("0012345678") {
                self.generated = None;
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
        self.editor_focused = response.has_focus();
        if response.changed() {
            self.generated = None;
            self.recall = 0;
            self.state.edit(value);
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let enabled = !self.state.reading() && self.input_valid();
        if (button(
            ui,
            l.buttons[3],
            self.strings.generate_barcode,
            enabled,
            true,
        ) || enter)
            && enabled
        {
            self.do_generate(ui.ctx());
        }
        let clear = !self.state.editor.text.is_empty()
            || !matches!(self.state.source, Source::Idle)
            || self.generated.is_some();
        if button(ui, l.buttons[4], self.strings.clear, clear, false) {
            // Clear resets the capture session but keeps turn metrics and
            // the persisted-settings choices applied to the workflow.
            let mut fresh = Workflow::default();
            std::mem::swap(&mut fresh.metrics, &mut self.state.metrics);
            self.state = fresh;
            self.state.set_camera_index(self.settings.camera_index);
            self.state.auto.set_enabled(self.settings.auto_continuous);
            self.generated = None;
            self.notice = None;
            self.preview = None;
            self.barcode = None;
            self.reset_input(ui.ctx());
            ui.ctx().request_repaint();
        }
        let input_invalid = !self.state.editor.text.is_empty() && !self.input_valid();
        paint::review(
            ui.painter(),
            l,
            &self.state,
            response.has_focus(),
            &self.strings,
            input_invalid,
            self.generated.is_some(),
        );
    }

    fn output(&mut self, ui: &Ui, l: &Layout) {
        // Keep the original numeric path displayable when a code was
        // produced directly through the editor (existing tests do this).
        if self.generated.is_none()
            && let Some(code) = &self.state.editor.code
        {
            let digits = code.number.clone();
            self.generated = Some(Generated {
                modules: code.modules().to_vec(),
                value: digits.as_str().to_owned(),
                label: digits.as_str().to_owned(),
                symbology: "Code128",
                history_value: Some(digits),
            });
        }
        let Some(generated) = &self.generated else {
            self.barcode = None;
            paint::empty_code(ui.painter(), l.bars, &self.strings);
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let pixels = (l.bars.width() * ppp).floor() as usize;
        if self.barcode.as_ref().is_none_or(|b| {
            b.width != pixels || b.number != generated.label || b.kind != generated.symbology
        }) {
            let row = match &self.state.editor.code {
                Some(code) if generated.symbology == "Code128" => barcode_row(code, pixels),
                _ => modules_row(&generated.modules, pixels),
            };
            let Some(row) = row else {
                paint::label(
                    ui.painter(),
                    l.bars.center(),
                    Align2::CENTER_CENTER,
                    self.strings.enlarge_for_barcode,
                    16.,
                    paint::AMBER,
                );
                self.barcode = None;
                return;
            };
            self.barcode = Some(CodeTexture {
                width: pixels,
                number: generated.label.clone(),
                kind: generated.symbology,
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
                generated.label.as_str(),
                FontId::monospace(20.),
                Color32::BLACK,
            );
        }
    }
}

/// Integer-scaled single row for any symbology's module vector. Same
/// whole-pixel rules as `Barcode::bars`: at least 2 px per module, cap 8.
fn modules_row(modules: &[bool], width: usize) -> Option<ColorImage> {
    let count = modules.len();
    if count == 0 {
        return None;
    }
    let unit = (width / count).min(8);
    if unit < 2 {
        return None;
    }
    let mut line = vec![255u8; width];
    let mut x = (width - count * unit) / 2;
    for &black in modules {
        if black {
            line[x..x + unit].fill(0);
        }
        x += unit;
    }
    Some(ColorImage::from_gray([width, 1], &line))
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
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        });
        for path in dropped {
            self.handle_drop(path, ctx);
        }
        let typing_due = matches!(
            &self.pending_type,
            Some((deadline, _)) if Instant::now() >= *deadline
        );
        if typing_due {
            let Some((_, text)) = self.pending_type.take() else {
                unreachable!("typing_due implies a pending value");
            };
            if let Err(error) = output::type_text(&text, self.settings.wedge_enter) {
                self.notice = Some(self.strings.operation_failed(&error.to_string()));
            } else {
                self.notice = None;
            }
        }
        if let Some(receiver) = &self.dispatch_rx {
            match receiver.try_recv() {
                Ok(Ok(())) => {
                    self.state.metrics.record(MetricEvent::Dispatched);
                    self.notice = Some(self.strings.notice_dispatched.to_owned());
                    self.dispatch_rx = None;
                }
                Ok(Err(message)) => {
                    self.state.metrics.record(MetricEvent::DispatchFailed);
                    self.notice = Some(self.strings.operation_failed(&message));
                    self.dispatch_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.state.metrics.record(MetricEvent::DispatchFailed);
                    self.dispatch_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        match self.state.tick() {
            Update::Text => {
                self.generated = None;
                self.reset_input(ctx);
                self.update_preview(ctx);
            }
            Update::Video | Update::Status => self.update_preview(ctx),
            Update::None => (),
        }
        if self.state.active()
            || self.state.reading()
            || self.pending_type.is_some()
            || self.dispatch_rx.is_some()
        {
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
                self.strings.enlarge_or_reduce_zoom.into(),
                FontId::proportional(16.),
                INK,
                (screen.width() - 32.).max(1.),
            );
            let center = screen.center();
            ui.painter()
                .galley(center - message.size() * 0.5 - vec2(0., 28.), message, INK);
            let reset = Rect::from_center_size(center + vec2(0., 30.), vec2(160., 40.));
            if button(ui, reset, self.strings.reset_zoom, true, true) {
                ui.ctx().set_zoom_factor(1.);
            }
            return;
        }
        let context = ui.ctx().clone();
        self.handle_shortcuts(&context);
        let layout = Layout::new(screen);
        paint::header(
            ui.painter(),
            screen,
            &layout,
            &self.state,
            &self.strings,
            symbology_display(self.settings.symbology),
        );
        self.capture_controls(ui, &layout);
        self.editor(ui, &layout);
        paint::preview(
            ui.painter(),
            layout.preview,
            &self.state,
            self.preview.as_ref(),
            &self.strings,
        );
        self.output(ui, &layout);
        let footer_y = layout.output.bottom() - 12.;
        if let Some(notice) = &self.notice {
            paint::label(
                ui.painter(),
                pos2(layout.output.left() + 18., footer_y),
                Align2::LEFT_CENTER,
                notice,
                13.,
                paint::AMBER,
            );
        }
        let metrics = self.strings.metrics_line(
            self.state.metrics.total_generated(),
            self.state.metrics.get(MetricEvent::ManualEdit),
            self.state.metrics.get(MetricEvent::OcrConflict),
        );
        paint::label(
            ui.painter(),
            pos2(layout.output.right() - 18., footer_y),
            Align2::RIGHT_CENTER,
            metrics,
            13.,
            paint::MUTED,
        );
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
