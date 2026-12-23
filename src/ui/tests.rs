use super::*;
use crate::number::Digits;
use std::time::Instant;

fn render(app: &mut App, ctx: &Context, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(layout::rect(0., 0., 1040., 740.)),
        focused: true,
        events,
        ..Default::default()
    };
    app.poll(ctx);
    let mut output = ctx.run_ui(input, |ui| app.draw(ui));
    // No GPU backend in this test. Discard exactly this frame's upload requests.
    output.textures_delta.clear();
}

fn click(app: &mut App, ctx: &Context, pos: Pos2) {
    for pressed in [true, false] {
        render(
            app,
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                },
            ],
        );
    }
}

#[test]
fn shared_ui_sample_review_generate_edit_and_clear() {
    let ctx = Context::default();
    let mut app = App::default();
    let l = Layout::new(layout::rect(0., 0., 1040., 740.));
    render(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, l.buttons[2].center());
    let start = Instant::now();
    while app.state.reading() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
        render(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.state.editor.text, "0012345678");
    assert!(app.barcode.is_none());
    click(&mut app, &ctx, l.buttons[3].center());
    assert_eq!(app.barcode.as_ref().unwrap().number, "0012345678");
    click(&mut app, &ctx, l.field.center());
    render(&mut app, &ctx, vec![Event::Text("7".into())]);
    assert!(app.barcode.is_none());
    click(&mut app, &ctx, l.buttons[4].center());
    render(&mut app, &ctx, vec![]);
    assert!(app.state.editor.text.is_empty() && app.preview.is_none());
    render(&mut app, &ctx, vec![Event::Paste("0000456".into())]);
    click(&mut app, &ctx, l.buttons[3].center());
    assert_eq!(app.barcode.as_ref().unwrap().number, "0000456");
}

#[test]
fn pasted_multiline_and_oversized_values_cannot_make_a_code() {
    for value in ["012\r\n345", "1O3", "７８", &"0".repeat(1024)] {
        let mut app = App {
            focus: true,
            ..Default::default()
        };
        let ctx = Context::default();
        render(&mut app, &ctx, vec![]);
        render(&mut app, &ctx, vec![Event::Paste(value.to_owned())]);
        assert!(!app.state.editor.text.is_empty());
        assert!(app.state.editor.validate().is_err());
        assert!(app.state.editor.text.chars().count() <= MAX_DIGITS + 1);
        click(&mut app, &ctx, pos2(734., 429.));
        assert!(app.barcode.is_none());
    }
}

#[test]
fn forced_small_window_hides_the_code_without_losing_the_number() {
    let ctx = Context::default();
    let mut app = App::default();
    app.state.edit("0012".into());
    app.state.editor.generate();
    render(&mut app, &ctx, vec![]);
    assert!(app.barcode.is_some());
    let small = RawInput {
        screen_rect: Some(layout::rect(0., 0., 460., 335.)),
        ..Default::default()
    };
    let mut output = ctx.run_ui(small, |ui| app.draw(ui));
    output.textures_delta.clear();
    assert!(app.barcode.is_none());
    render(&mut app, &ctx, vec![]);
    assert_eq!(app.barcode.unwrap().number, "0012");
}

#[test]
fn exact_texture_is_black_and_white_for_all_lengths() {
    for len in 1..=MAX_DIGITS {
        let code = Barcode::new(Digits::parse(&"9".repeat(len)).unwrap());
        for w in [752, 956, 1195, 1434, 1912] {
            let row = barcode_row(&code, w).unwrap();
            assert_eq!(row.pixels().len(), w);
            assert!(
                row.pixels()
                    .iter()
                    .all(|&p| p == Color32::BLACK || p == Color32::WHITE)
            );
            assert!(
                row.pixels()[..24]
                    .iter()
                    .chain(&row.pixels()[w - 24..])
                    .all(|&p| p == Color32::WHITE)
            );
        }
    }
}

#[test]
fn ean_generation_history_and_duplicate_metrics_via_app() {
    let ctx = Context::default();
    let mut app = App {
        settings: Settings {
            symbology: SymbologyChoice::Ean13,
            ..Default::default()
        },
        ..Default::default()
    };
    app.state.edit("400638133393".into());
    app.do_generate(&ctx);
    let generated = app.generated.as_ref().unwrap();
    assert_eq!(generated.label, "4006381333931");
    assert_eq!(generated.value, "4006381333931");
    // 95 symbol modules + 11 left and 7 right quiet-zone modules.
    assert_eq!(generated.modules.len(), 113);
    assert_eq!(app.history.len(), 1);
    assert_eq!(app.state.metrics.total_generated(), 1);
    app.do_generate(&ctx);
    assert_eq!(app.history.len(), 1, "duplicate must not add a row");
    assert_eq!(app.history.entries()[0].count, 2);
    assert_eq!(app.state.metrics.get(MetricEvent::DuplicateGenerated), 1);
    assert!(app.notice.as_deref().unwrap().contains("4006381333931"));
}

#[test]
fn profile_rejects_generation_with_visible_notice() {
    let ctx = Context::default();
    let mut app = App {
        profile: ValidationProfile::fixed(4).unwrap(),
        ..Default::default()
    };
    app.state.edit("01234".into());
    assert!(!app.input_valid());
    app.do_generate(&ctx);
    assert!(app.generated.is_none());
    assert_eq!(app.state.metrics.total_generated(), 0);
    assert!(
        app.notice.is_some(),
        "rejection must be visible, not silent"
    );
}

#[test]
fn modules_row_keeps_integer_scaling_and_quiet_margins() {
    let modules = [false, false, true, true, false, false];
    let row = modules_row(&modules, 100).unwrap();
    let pixels: Vec<u8> = row
        .pixels()
        .iter()
        .map(|&pixel| if pixel == Color32::BLACK { 0 } else { 255 })
        .collect();
    // Unit is capped at 8 px, so 6 modules occupy 48 px centered at 26;
    // the two black modules land on 42..58.
    assert!(pixels[..42].iter().all(|&p| p == 255));
    assert!(pixels[42..58].iter().all(|&p| p == 0));
    assert!(pixels[58..].iter().all(|&p| p == 255));
    assert!(modules_row(&modules, 11).is_none());
}

#[test]
#[ignore = "emits synthetic texture scanlines for tests/verify_barcodes.py"]
fn emit_code_rows() {
    let pairs = (0..100).map(|i| format!("{i:02}"));
    let checks = ["0050", "0150", "0051"].map(str::to_owned);
    let series = "000987654321".repeat(4);
    let lengths = (1..=MAX_DIGITS).map(|n| series[..n].to_owned());
    for value in pairs.chain(checks).chain(lengths) {
        let code = Barcode::new(Digits::parse(&value).unwrap());
        let row = barcode_row(&code, 956).unwrap();
        let bits: String = row
            .pixels()
            .iter()
            .map(|&p| if p == Color32::BLACK { '1' } else { '0' })
            .collect();
        println!("WBC {value} {bits}");
    }
}
