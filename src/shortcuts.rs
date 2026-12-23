//! Pure keyboard-shortcut mapping for the whole capture-to-label cycle.
//!
//! This module is independent of egui (and of every other crate): the UI
//! translates its native key events into a [`KeyChord`], describes the
//! current application state in a [`ShortcutContext`], and calls
//! [`resolve`]. `resolve` only *names* the [`Command`] to run; executing
//! it (including any confirmation dialog) stays with the UI.
//!
//! # Default bindings
//!
//! Every binding needs the `Ctrl` modifier exactly as written: extra
//! modifiers do not match, so `Ctrl+Alt+K` and `Ctrl+Shift+K` resolve to
//! `None`. No bare (modifier-less) key is bound at all, which makes the
//! editing-safety rule below hold structurally rather than case by case.
//!
//! | Chord          | Command            | Available when       | Rationale |
//! |----------------|--------------------|----------------------|-----------|
//! | `Ctrl+K`       | `Capture`          | `can_capture`        | `F2` was rejected: it means rename/edit elsewhere, needs the Fn row on many laptops, and as a bare key could never fire safely from the text field. `K` is free in egui `TextEdit`. |
//! | `Ctrl+Enter`   | `Generate`         | `has_text`           | The explicit "build the code now" chord. Bare `Enter` is never claimed here (see safety rules). |
//! | `Ctrl+U`       | `ClearEditor`      | `has_text`           | Unix line-editing "clear line"; there is no `Delete`/`Backspace` variant in [`Key`], and clear-line is exactly this command. |
//! | `Ctrl+N`       | `NewCapture`       | always               | N for New: reset the cycle for the next item. Idempotent when already empty, so it needs no guard; the UI may confirm if it would discard a generated code. |
//! | `Ctrl+Shift+C` | `CopyValue`        | `has_code`           | Plain `Ctrl+C` is *never* bound, so copying a text selection keeps working in every context; the shifted chord copies the generated value instead. |
//! | `Ctrl+T`       | `TypeValue`        | `has_code`           | T for Type: sends the value to another application as keystrokes, so it must never fire without a generated code behind it. |
//! | `Ctrl+S`       | `SaveLabel`        | `has_code`           | The universal Save chord. Nothing to save before a code exists. |
//! | `Ctrl+M`       | `ToggleContinuous` | `camera_live`        | M for continuous Mode. In terminals `Ctrl+M` is the carriage-return byte, but this is a GUI: egui reports `Key::M` and `Key::Enter` as distinct keys, so the two never alias here. `Ctrl+Space` was rejected because it toggles IMEs. Continuous capture is a live-camera mode, hence the guard. |
//! | `Ctrl+P`       | `CycleProfile`     | always               | P for Profile. `Ctrl+P` is Print in many applications; this one has no print command (`Ctrl+S` saves instead), so the chord is free. If printing is ever added, this binding must move. |
//! | `Ctrl+Y`       | `CycleSymbology`   | `!editing_text`      | Y for sYmbology. On Windows `Ctrl+Y` is the editor Redo chord, so while the text field has focus this binding is suppressed and Redo keeps the chord. |
//! | `Ctrl+L`       | `ToggleLanguage`   | always               | L for Language. The browser meaning (address bar) does not apply to a desktop window. |
//! | `Ctrl+ArrowUp` | `RecallPrevious`   | `history_non_empty`  | Shell-style history recall. Bare `ArrowUp` stays cursor movement, and word-jump uses `Ctrl+Left`/`Ctrl+Right`, so `Up` is free. `ArrowDown` is deliberately unbound until there is a "next" to recall. |
//! | `Ctrl+E`       | `FocusEditor`      | always               | E for Editor: jump back to the digit field from anywhere. `Ctrl+F` was rejected because users read it as Find. |
//!
//! Deliberately unbound, in every context: `Ctrl+A`, `Ctrl+C`, `Ctrl+V`,
//! `Ctrl+X`, `Ctrl+Z`, `Ctrl+Shift+Z` (standard text editing); `Escape`
//! with or without modifiers (this layer never turns `Escape` into
//! anything, destructive or not — the UI may still use it locally for
//! dialogs); all function keys `F1`..=`F12` (supported by [`Key`] for
//! translation completeness, bound nowhere); and every bare key.
//!
//! # Safety rules
//!
//! These are enforced by [`resolve`] and covered by tests:
//!
//! 1. While `editing_text` is true, no modifier-less key can produce a
//!    command. (Stronger: no modifier-less key ever produces one.)
//!    In particular bare `Enter` always resolves to `None`: inside the
//!    editor, `Enter` already generates through the `TextEdit`'s own
//!    submit path in the UI, and this mapping must not double-fire or
//!    steal that key. Only `Ctrl+Enter` means [`Command::Generate`].
//! 2. `Ctrl+C` never resolves to [`Command::CopyValue`] — not while
//!    editing, not outside it. `CopyValue` lives only on `Ctrl+Shift+C`,
//!    which does not collide with copying a selection, so it is allowed
//!    whether or not the editor has focus (it still needs `has_code`).
//! 3. Commands that act on a generated code ([`Command::CopyValue`],
//!    [`Command::TypeValue`], [`Command::SaveLabel`]) require
//!    `has_code`; [`Command::Generate`] and [`Command::ClearEditor`]
//!    require `has_text`; [`Command::Capture`] requires `can_capture`;
//!    [`Command::ToggleContinuous`] requires `camera_live`; and
//!    [`Command::RecallPrevious`] requires `history_non_empty`.
//!    `can_capture` is expected to already imply a live, idle camera
//!    (the UI computes it from `camera_live` and its busy state), so
//!    `Capture` does not check `camera_live` a second time.
//! 4. While editing, `Ctrl+Y` resolves to `None` so the editor's Redo
//!    keeps working; [`Command::CycleSymbology`] is the only
//!    `Ctrl`-chord suppressed by `editing_text`. Every other bound
//!    chord stays available from inside the editor, because none of
//!    them collide with egui `TextEdit` editing chords.
//! 5. Invalid keys never resolve: `Function(0)`, `Function(13)`, and
//!    `Char` values outside ASCII `a`..=`z` (after normalisation).
//!
//! # Translating from egui
//!
//! The UI builds chords from egui `InputState` roughly like this
//! (pseudo-code — this module must not depend on egui):
//!
//! ```text
//! for egui_key in [A..=Z, Enter, Escape, ArrowUp, ArrowDown, F1..=F12] {
//!     if input.key_pressed(egui_key) {
//!         let key = match egui_key {
//!             Key::A..=Key::Z => Key::from_char(letter),  // 'a'..='z'
//!             Key::Enter      => Some(Key::Enter),
//!             Key::Escape     => Some(Key::Escape),
//!             Key::ArrowUp    => Some(Key::ArrowUp),
//!             Key::ArrowDown  => Some(Key::ArrowDown),
//!             Key::F1..=Key::F12 => Key::function(1..=12),
//!         };
//!         let chord = KeyChord::new(
//!             input.modifiers.command, // see macOS note below
//!             input.modifiers.shift,
//!             input.modifiers.alt,
//!             key?,
//!         );
//!         if let Some(command) = shortcuts::resolve(chord, &context) {
//!             // Consume the key (egui's consume_key) so the focused
//!             // TextEdit does not also act on it, then run command.
//!         }
//!     }
//! }
//! ```
//!
//! On macOS, feed egui's `Modifiers::command` (the Cmd key) into the
//! `ctrl` field — `modifiers.command` is Cmd on macOS and Ctrl
//! elsewhere, which is exactly the platform-native shortcut modifier.
//! This module still calls it `ctrl` and [`help_lines`] spells labels
//! with "Ctrl"; the macOS UI may render that as Cmd when displaying.

/// An application action a keyboard chord can trigger.
///
/// `resolve` only names the command; the UI executes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// Capture the current camera frame and read a value from it.
    Capture,
    /// Generate the barcode from the editor text.
    Generate,
    /// Clear the editor text.
    ClearEditor,
    /// Reset the cycle to start a fresh capture.
    NewCapture,
    /// Copy the generated value to the clipboard.
    CopyValue,
    /// Type the generated value into another application.
    TypeValue,
    /// Save the generated label to a file.
    SaveLabel,
    /// Toggle continuous auto-capture.
    ToggleContinuous,
    /// Advance to the next camera/process profile.
    CycleProfile,
    /// Advance to the next barcode symbology.
    CycleSymbology,
    /// Toggle the UI language.
    ToggleLanguage,
    /// Recall the previously generated value into the editor.
    RecallPrevious,
    /// Move keyboard focus back to the editor.
    FocusEditor,
}

/// A single physical key, independent of modifiers.
///
/// `Char` only has meaning for ASCII letters: construction through
/// [`Key::from_char`] and [`KeyChord::new`] normalises `A`..=`Z` to
/// lowercase, so a letter typed with Shift (or Caps Lock) is the same
/// key as without — the Shift state lives only in [`KeyChord::shift`].
/// Digits, symbols, and non-ASCII letters have no `Key` representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// An ASCII letter key, stored lowercase (`'a'`..=`'z'`).
    Char(char),
    Enter,
    Escape,
    ArrowUp,
    ArrowDown,
    /// A function key; only `1..=12` is valid.
    Function(u8),
}

impl Key {
    /// Build a `Char` key from an ASCII letter, normalising uppercase
    /// to lowercase. Returns `None` for digits, symbols, and
    /// non-ASCII characters.
    pub fn from_char(c: char) -> Option<Self> {
        c.is_ascii_alphabetic()
            .then(|| Self::Char(c.to_ascii_lowercase()))
    }

    /// Build a function key. Returns `None` outside `1..=12`.
    pub fn function(n: u8) -> Option<Self> {
        (1..=12).contains(&n).then_some(Self::Function(n))
    }

    /// Whether this key can take part in a shortcut: a normalised
    /// ASCII letter, one of the named keys, or `Function(1..=12)`.
    ///
    /// Variants can still be constructed directly with invalid
    /// payloads (e.g. `Key::Char('1')`); such keys are invalid and
    /// [`resolve`] always maps them to `None`.
    pub fn is_valid(&self) -> bool {
        match *self {
            Self::Char(c) => c.is_ascii_lowercase(),
            Self::Function(n) => (1..=12).contains(&n),
            _ => true,
        }
    }

    /// Lowercase an ASCII letter payload; anything else is unchanged
    /// (and stays invalid, so `is_valid` still rejects it).
    fn normalized(self) -> Self {
        match self {
            Self::Char(c) => Self::Char(c.to_ascii_lowercase()),
            other => other,
        }
    }
}

/// A key plus its modifier state — the unit [`resolve`] matches on.
///
/// The `ctrl` field means "the platform shortcut modifier": on macOS
/// the translation layer must feed egui's `Modifiers::command` (Cmd)
/// into it, as documented at the top of this module. Matching is
/// exact: a chord with an extra modifier set does not match a binding
/// that lacks it.
///
/// Prefer [`KeyChord::new`] over a struct literal so letter keys are
/// normalised even if the translation layer hands over an uppercase
/// `Char`. [`resolve`] normalises again defensively, so a literal
/// chord still behaves the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl KeyChord {
    /// Build a chord, normalising `key` (an uppercase letter becomes
    /// the same lowercase letter key; `shift` stays as passed, so
    /// `Ctrl+Shift+C` keeps its Shift while staying the `c` key).
    pub fn new(ctrl: bool, shift: bool, alt: bool, key: Key) -> Self {
        Self {
            ctrl,
            shift,
            alt,
            key: key.normalized(),
        }
    }

    /// Whether this chord's key is valid. Invalid chords never resolve.
    pub fn is_valid(&self) -> bool {
        self.key.normalized().is_valid()
    }
}

/// The application state [`resolve`] is allowed to look at.
///
/// All fields are plain snapshots the UI fills per key event; this
/// module reads nothing else, so the mapping is pure and testable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortcutContext {
    /// The text editor currently has keyboard focus.
    pub editing_text: bool,
    /// Live video is flowing from the camera.
    pub camera_live: bool,
    /// A capture may start now (live camera, no read already running).
    pub can_capture: bool,
    /// A barcode has been generated from the current value.
    pub has_code: bool,
    /// The editor holds non-empty text.
    pub has_text: bool,
    /// The session history holds at least one earlier value.
    pub history_non_empty: bool,
}

/// One row of the default binding table: the single source of truth
/// for both [`resolve`] and [`help_lines`].
struct Binding {
    chord: KeyChord,
    command: Command,
    label: &'static str,
}

const BINDINGS: &[Binding] = &[
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('k'),
        },
        command: Command::Capture,
        label: "Ctrl+K",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Enter,
        },
        command: Command::Generate,
        label: "Ctrl+Enter",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('u'),
        },
        command: Command::ClearEditor,
        label: "Ctrl+U",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('n'),
        },
        command: Command::NewCapture,
        label: "Ctrl+N",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: true,
            alt: false,
            key: Key::Char('c'),
        },
        command: Command::CopyValue,
        label: "Ctrl+Shift+C",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('t'),
        },
        command: Command::TypeValue,
        label: "Ctrl+T",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('s'),
        },
        command: Command::SaveLabel,
        label: "Ctrl+S",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('m'),
        },
        command: Command::ToggleContinuous,
        label: "Ctrl+M",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('p'),
        },
        command: Command::CycleProfile,
        label: "Ctrl+P",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('y'),
        },
        command: Command::CycleSymbology,
        label: "Ctrl+Y",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('l'),
        },
        command: Command::ToggleLanguage,
        label: "Ctrl+L",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::ArrowUp,
        },
        command: Command::RecallPrevious,
        label: "Ctrl+ArrowUp",
    },
    Binding {
        chord: KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('e'),
        },
        command: Command::FocusEditor,
        label: "Ctrl+E",
    },
];

/// Whether `command` may run in `ctx`. Chord matching happens in
/// [`resolve`]; this holds only the per-command state guards listed
/// in the module-level safety rules.
fn allowed(command: Command, ctx: &ShortcutContext) -> bool {
    match command {
        Command::Capture => ctx.can_capture,
        Command::Generate | Command::ClearEditor => ctx.has_text,
        Command::CopyValue | Command::TypeValue | Command::SaveLabel => ctx.has_code,
        Command::ToggleContinuous => ctx.camera_live,
        // Ctrl+Y is the editor's Redo chord while the text field
        // has focus, so cycling the symbology yields to it there.
        Command::CycleSymbology => !ctx.editing_text,
        Command::RecallPrevious => ctx.history_non_empty,
        Command::NewCapture
        | Command::CycleProfile
        | Command::ToggleLanguage
        | Command::FocusEditor => true,
    }
}

/// Map a chord to the command it triggers in `ctx`, or `None` when
/// the chord is unbound, invalid, or blocked by the context guards.
///
/// `None` always means "not a shortcut — let the UI keep the key"
/// (text editing, cursor movement, the `TextEdit`'s own `Enter`
/// submit, `Ctrl+C` copying a selection, and so on).
pub fn resolve(chord: KeyChord, ctx: &ShortcutContext) -> Option<Command> {
    let chord = KeyChord::new(chord.ctrl, chord.shift, chord.alt, chord.key);
    if !chord.is_valid() {
        return None;
    }
    // No binding lacks Ctrl, so bare keys — including bare Enter,
    // Escape, arrows, and letters — fall out here in every context,
    // editing or not. The lookup below stays exact regardless.
    BINDINGS
        .iter()
        .find(|binding| binding.chord == chord)
        .filter(|binding| allowed(binding.command, ctx))
        .map(|binding| binding.command)
}

/// Human-readable shortcut labels paired with their commands, for a
/// help overlay or menu. Labels are fully formed (`"Ctrl+Enter"`);
/// translating the *command names* into the UI language is the
/// caller's (i18n) job — pair each [`Command`] with its localised
/// description there. Order matches the module-level table.
pub fn help_lines() -> Vec<(&'static str, Command)> {
    BINDINGS
        .iter()
        .map(|binding| (binding.label, binding.command))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(key: Key) -> KeyChord {
        KeyChord::new(true, false, false, key)
    }

    fn bare(key: Key) -> KeyChord {
        KeyChord::new(false, false, false, key)
    }

    /// A state where every guard passes and the editor is not focused.
    fn ready() -> ShortcutContext {
        ShortcutContext {
            editing_text: false,
            camera_live: true,
            can_capture: true,
            has_code: true,
            has_text: true,
            history_non_empty: true,
        }
    }

    /// The same state with the text editor focused.
    fn editing() -> ShortcutContext {
        ShortcutContext {
            editing_text: true,
            ..ready()
        }
    }

    #[test]
    fn every_documented_chord_resolves_to_its_command() {
        let cases = [
            (ctrl(Key::Char('k')), Command::Capture),
            (ctrl(Key::Enter), Command::Generate),
            (ctrl(Key::Char('u')), Command::ClearEditor),
            (ctrl(Key::Char('n')), Command::NewCapture),
            (
                KeyChord::new(true, true, false, Key::Char('c')),
                Command::CopyValue,
            ),
            (ctrl(Key::Char('t')), Command::TypeValue),
            (ctrl(Key::Char('s')), Command::SaveLabel),
            (ctrl(Key::Char('m')), Command::ToggleContinuous),
            (ctrl(Key::Char('p')), Command::CycleProfile),
            (ctrl(Key::Char('y')), Command::CycleSymbology),
            (ctrl(Key::Char('l')), Command::ToggleLanguage),
            (ctrl(Key::ArrowUp), Command::RecallPrevious),
            (ctrl(Key::Char('e')), Command::FocusEditor),
        ];
        for (chord, expected) in cases {
            assert_eq!(resolve(chord, &ready()), Some(expected), "chord {chord:?}");
        }
    }

    #[test]
    fn every_help_line_label_matches_a_resolving_chord() {
        let cases: [(&str, KeyChord, Command); 13] = [
            ("Ctrl+K", ctrl(Key::Char('k')), Command::Capture),
            ("Ctrl+Enter", ctrl(Key::Enter), Command::Generate),
            ("Ctrl+U", ctrl(Key::Char('u')), Command::ClearEditor),
            ("Ctrl+N", ctrl(Key::Char('n')), Command::NewCapture),
            (
                "Ctrl+Shift+C",
                KeyChord::new(true, true, false, Key::Char('c')),
                Command::CopyValue,
            ),
            ("Ctrl+T", ctrl(Key::Char('t')), Command::TypeValue),
            ("Ctrl+S", ctrl(Key::Char('s')), Command::SaveLabel),
            ("Ctrl+M", ctrl(Key::Char('m')), Command::ToggleContinuous),
            ("Ctrl+P", ctrl(Key::Char('p')), Command::CycleProfile),
            ("Ctrl+Y", ctrl(Key::Char('y')), Command::CycleSymbology),
            ("Ctrl+L", ctrl(Key::Char('l')), Command::ToggleLanguage),
            ("Ctrl+ArrowUp", ctrl(Key::ArrowUp), Command::RecallPrevious),
            ("Ctrl+E", ctrl(Key::Char('e')), Command::FocusEditor),
        ];
        assert_eq!(
            help_lines(),
            cases
                .iter()
                .map(|(label, _, command)| (*label, *command))
                .collect::<Vec<_>>()
        );
        for (label, chord, command) in cases {
            assert_eq!(
                resolve(chord, &ready()),
                Some(command),
                "help label {label}"
            );
        }
    }

    #[test]
    fn resolve_distinguishes_arrows() {
        assert_eq!(
            resolve(ctrl(Key::ArrowUp), &ready()),
            Some(Command::RecallPrevious)
        );
        assert_eq!(resolve(ctrl(Key::ArrowDown), &ready()), None);
    }

    #[test]
    fn capture_requires_can_capture() {
        let ctx = ShortcutContext {
            can_capture: false,
            ..ready()
        };
        assert_eq!(resolve(ctrl(Key::Char('k')), &ctx), None);
    }

    #[test]
    fn generate_and_clear_require_text() {
        let ctx = ShortcutContext {
            has_text: false,
            ..ready()
        };
        assert_eq!(resolve(ctrl(Key::Enter), &ctx), None);
        assert_eq!(resolve(ctrl(Key::Char('u')), &ctx), None);
    }

    #[test]
    fn code_commands_require_has_code() {
        let ctx = ShortcutContext {
            has_code: false,
            ..ready()
        };
        assert_eq!(
            resolve(KeyChord::new(true, true, false, Key::Char('c')), &ctx),
            None
        );
        assert_eq!(resolve(ctrl(Key::Char('t')), &ctx), None);
        assert_eq!(resolve(ctrl(Key::Char('s')), &ctx), None);
    }

    #[test]
    fn toggle_continuous_requires_live_camera() {
        let ctx = ShortcutContext {
            camera_live: false,
            ..ready()
        };
        assert_eq!(resolve(ctrl(Key::Char('m')), &ctx), None);
    }

    #[test]
    fn recall_previous_requires_history() {
        let ctx = ShortcutContext {
            history_non_empty: false,
            ..ready()
        };
        assert_eq!(resolve(ctrl(Key::ArrowUp), &ctx), None);
    }

    #[test]
    fn cycle_symbology_yields_to_editor_redo_while_editing() {
        assert_eq!(resolve(ctrl(Key::Char('y')), &editing()), None);
    }

    #[test]
    fn unguarded_commands_fire_in_an_empty_context() {
        let empty = ShortcutContext::default();
        assert_eq!(
            resolve(ctrl(Key::Char('n')), &empty),
            Some(Command::NewCapture)
        );
        assert_eq!(
            resolve(ctrl(Key::Char('p')), &empty),
            Some(Command::CycleProfile)
        );
        assert_eq!(
            resolve(ctrl(Key::Char('l')), &empty),
            Some(Command::ToggleLanguage)
        );
        assert_eq!(
            resolve(ctrl(Key::Char('e')), &empty),
            Some(Command::FocusEditor)
        );
    }

    #[test]
    fn bare_keys_never_resolve_while_editing() {
        for key in [
            Key::Char('a'),
            Key::Char('c'),
            Key::Char('e'),
            Key::Char('k'),
            Key::Char('l'),
            Key::Char('m'),
            Key::Char('n'),
            Key::Char('p'),
            Key::Char('s'),
            Key::Char('t'),
            Key::Char('u'),
            Key::Char('y'),
            Key::Char('z'),
            Key::Enter,
            Key::Escape,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Function(1),
            Key::Function(2),
            Key::Function(12),
        ] {
            assert_eq!(
                resolve(bare(key), &editing()),
                None,
                "bare {key:?} while editing"
            );
        }
    }

    #[test]
    fn enter_is_generate_only_with_ctrl() {
        assert_eq!(
            resolve(ctrl(Key::Enter), &editing()),
            Some(Command::Generate)
        );
        assert_eq!(resolve(ctrl(Key::Enter), &ready()), Some(Command::Generate));
        // Bare Enter is never claimed here: the UI's TextEdit submit
        // path owns it inside the editor, and it is inert outside.
        assert_eq!(resolve(bare(Key::Enter), &editing()), None);
        assert_eq!(resolve(bare(Key::Enter), &ready()), None);
    }

    #[test]
    fn shift_or_alt_alone_is_not_a_binding() {
        assert_eq!(
            resolve(KeyChord::new(false, true, false, Key::Char('k')), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(false, false, true, Key::Char('k')), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(false, true, false, Key::Enter), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(false, false, true, Key::Enter), &ready()),
            None
        );
    }

    #[test]
    fn escape_is_never_bound() {
        assert_eq!(resolve(ctrl(Key::Escape), &ready()), None);
        assert_eq!(resolve(ctrl(Key::Escape), &editing()), None);
    }

    #[test]
    fn ctrl_c_copies_selection_but_ctrl_shift_c_copies_the_value() {
        let plain = ctrl(Key::Char('c'));
        let shifted = KeyChord::new(true, true, false, Key::Char('c'));
        // Plain Ctrl+C belongs to the editor's copy-selection in
        // both contexts, even when a value is available to copy.
        assert_eq!(resolve(plain, &ready()), None);
        assert_eq!(resolve(plain, &editing()), None);
        // The shifted chord copies the generated value in both.
        assert_eq!(resolve(shifted, &ready()), Some(Command::CopyValue));
        assert_eq!(resolve(shifted, &editing()), Some(Command::CopyValue));
        // Without a generated code the shifted chord copies nothing,
        // inside or outside the editor.
        let no_code = ShortcutContext {
            has_code: false,
            ..ready()
        };
        let no_code_editing = ShortcutContext {
            has_code: false,
            ..editing()
        };
        assert_eq!(resolve(shifted, &no_code), None);
        assert_eq!(resolve(shifted, &no_code_editing), None);
    }

    #[test]
    fn editing_keeps_safe_ctrl_chords_and_releases_standard_editing_ones() {
        let ctx = editing();
        assert_eq!(resolve(ctrl(Key::Char('k')), &ctx), Some(Command::Capture));
        assert_eq!(
            resolve(ctrl(Key::Char('u')), &ctx),
            Some(Command::ClearEditor)
        );
        assert_eq!(
            resolve(ctrl(Key::ArrowUp), &ctx),
            Some(Command::RecallPrevious)
        );
        // Standard editor chords are never shortcuts. Note Ctrl+C is
        // pinned by its own test above.
        assert_eq!(resolve(ctrl(Key::Char('a')), &ctx), None);
        assert_eq!(resolve(ctrl(Key::Char('v')), &ctx), None);
        assert_eq!(resolve(ctrl(Key::Char('x')), &ctx), None);
        assert_eq!(resolve(ctrl(Key::Char('z')), &ctx), None);
        assert_eq!(
            resolve(KeyChord::new(true, true, false, Key::Char('z')), &ctx),
            None
        );
    }

    #[test]
    fn extra_modifiers_do_not_match_a_binding() {
        assert_eq!(
            resolve(KeyChord::new(true, false, true, Key::Char('k')), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(true, true, false, Key::Char('k')), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(true, false, true, Key::Enter), &ready()),
            None
        );
        assert_eq!(
            resolve(KeyChord::new(true, true, true, Key::Char('c')), &ready()),
            None
        );
    }

    #[test]
    fn letter_keys_are_normalised_to_lowercase() {
        let chord = KeyChord::new(true, false, false, Key::Char('K'));
        assert_eq!(chord.key, Key::Char('k'));
        assert_eq!(resolve(chord, &ready()), Some(Command::Capture));
        // A chord built as a struct literal, skipping the
        // constructor, is normalised again by resolve.
        let literal = KeyChord {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Char('K'),
        };
        assert_eq!(resolve(literal, &ready()), Some(Command::Capture));
        // A letter with Shift is still the same letter key.
        assert_eq!(
            resolve(KeyChord::new(true, true, false, Key::Char('C')), &ready()),
            Some(Command::CopyValue)
        );
        assert_eq!(
            resolve(KeyChord::new(true, true, false, Key::Char('c')), &ready()),
            Some(Command::CopyValue)
        );
    }

    #[test]
    fn key_constructors_accept_only_ascii_letters_and_f1_to_f12() {
        assert_eq!(Key::from_char('a'), Some(Key::Char('a')));
        assert_eq!(Key::from_char('Z'), Some(Key::Char('z')));
        assert_eq!(Key::from_char('1'), None);
        assert_eq!(Key::from_char('+'), None);
        assert_eq!(Key::from_char('\u{00f1}'), None);
        assert_eq!(Key::function(1), Some(Key::Function(1)));
        assert_eq!(Key::function(12), Some(Key::Function(12)));
        assert_eq!(Key::function(0), None);
        assert_eq!(Key::function(13), None);
    }

    #[test]
    fn invalid_keys_never_resolve() {
        assert!(!Key::Function(0).is_valid());
        assert!(!Key::Function(13).is_valid());
        assert!(!Key::Char('1').is_valid());
        assert!(!ctrl(Key::Function(0)).is_valid());
        assert_eq!(resolve(ctrl(Key::Function(0)), &ready()), None);
        assert_eq!(resolve(ctrl(Key::Function(13)), &ready()), None);
        assert_eq!(resolve(bare(Key::Function(0)), &ready()), None);
        assert_eq!(resolve(ctrl(Key::Char('1')), &ready()), None);
        assert_eq!(resolve(ctrl(Key::Char('\u{00f1}')), &ready()), None);
        // Valid function keys are translatable but deliberately unbound.
        assert!(Key::Function(2).is_valid());
        assert_eq!(resolve(ctrl(Key::Function(2)), &ready()), None);
        assert_eq!(resolve(bare(Key::Function(2)), &ready()), None);
    }

    #[test]
    fn help_lines_are_the_exact_documented_labels() {
        assert_eq!(
            help_lines(),
            vec![
                ("Ctrl+K", Command::Capture),
                ("Ctrl+Enter", Command::Generate),
                ("Ctrl+U", Command::ClearEditor),
                ("Ctrl+N", Command::NewCapture),
                ("Ctrl+Shift+C", Command::CopyValue),
                ("Ctrl+T", Command::TypeValue),
                ("Ctrl+S", Command::SaveLabel),
                ("Ctrl+M", Command::ToggleContinuous),
                ("Ctrl+P", Command::CycleProfile),
                ("Ctrl+Y", Command::CycleSymbology),
                ("Ctrl+L", Command::ToggleLanguage),
                ("Ctrl+ArrowUp", Command::RecallPrevious),
                ("Ctrl+E", Command::FocusEditor),
            ]
        );
    }
}
