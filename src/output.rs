//! Direct value output: type a short value into the focused application
//! without an intermediate barcode scanner ("keyboard wedge").
//!
//! The module is split into a pure, OS-independent planner
//! ([`plan_typing`] plus [`expand_key_events`]) that is fully testable, and
//! a thin OS sender ([`type_text`]) that executes a plan. On 64-bit Windows
//! the sender calls `SendInput` through a minimal hand-written FFI (no
//! crates). On every other platform it returns
//! [`OutputError::Unsupported`] and never pretends to have typed anything.
//!
//! # Fail-closed contract
//!
//! The planner accepts only printable ASCII (code points `32..=126`) up to
//! [`MAX_TEXT_LEN`] characters. Arbitrary Unicode, control characters and
//! embedded newlines are rejected, so text coming from OCR can never turn
//! into a keystroke sequence the caller did not ask for. Enter is appended
//! only when `press_enter` is explicitly set, exactly once at the end.
//!
//! # Caller contract (focus and safety)
//!
//! `SendInput` injects into whatever window currently has keyboard focus;
//! this module cannot choose or steal a target window. Callers must call
//! [`type_text`] only in response to an explicit user action (for example a
//! dedicated "type value" button), never automatically right after a decode
//! or OCR result: a focus change between planning and sending would deliver
//! the value to the wrong application, possibly submitting a form.
//!
//! # Clipboard
//!
//! Clipboard copy is not implemented here: the UI layer already has it via
//! egui's `ctx.copy_text(...)`. This module only covers keystroke output.
//!
//! FFI layout and flag values follow the Microsoft documentation:
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput>,
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-input>,
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-keybdinput>.

use std::fmt;

/// Maximum number of text characters a single typing plan may carry.
/// The optional trailing Enter does not count against this limit.
pub const MAX_TEXT_LEN: usize = 48;

/// Virtual-key code for the Enter key (`VK_RETURN`).
pub const VK_RETURN: u16 = 0x0D;

/// One logical key in a typing plan.
///
/// [`plan_typing`] only ever emits [`PlannedKey::Unicode`] plus an optional
/// trailing [`PlannedKey::Enter`]. [`PlannedKey::Virtual`] exists so the
/// down/up expansion can model virtual-key presses generically; the planner
/// never produces it today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlannedKey {
    /// A character sent with `KEYEVENTF_UNICODE`; the value is a UTF-16
    /// code unit. The planner only emits printable ASCII, where the code
    /// point is its own single UTF-16 code unit.
    Unicode(u16),
    /// The Enter key (`VK_RETURN`), emitted at most once at the end of a
    /// plan and only on explicit request.
    Enter,
    /// A Windows virtual-key code. Never emitted by [`plan_typing`].
    Virtual(u16),
}

/// Whether a [`KeyEvent`] presses or releases its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTransition {
    Down,
    Up,
}

/// A single key-down or key-up action; every [`PlannedKey`] expands to a
/// `Down` event followed by its matching `Up` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: PlannedKey,
    pub transition: KeyTransition,
}

/// Why planning or sending a value failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputError {
    /// The text was empty; there is nothing to type (Enter alone is not
    /// typed either).
    Empty,
    /// The text has more than [`MAX_TEXT_LEN`] characters.
    TooLong,
    /// A character outside printable ASCII `32..=126` was found. `index` is
    /// the byte index of the first rejected character; because everything
    /// before it is ASCII, it also equals its character index.
    InvalidCharacter { index: usize },
    /// Keystroke injection is unavailable on this platform (only 64-bit
    /// Windows is supported).
    Unsupported,
    /// `SendInput` inserted `sent` of the `expected` events. `code` is the
    /// `GetLastError` value captured immediately after the call; it may be
    /// `0` when UIPI silently blocked the injection.
    Partial {
        sent: usize,
        expected: usize,
        code: u32,
    },
    /// `SendInput` inserted no events at all. `code` is the `GetLastError`
    /// value captured immediately after the call; it may be `0` when UIPI
    /// silently blocked the injection.
    Os { code: u32 },
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "nothing to type: the value is empty"),
            Self::TooLong => {
                write!(f, "the value exceeds {MAX_TEXT_LEN} characters")
            }
            Self::InvalidCharacter { index } => {
                write!(f, "character at byte index {index} is not printable ASCII")
            }
            Self::Unsupported => {
                write!(f, "keystroke output is not supported on this platform")
            }
            Self::Partial {
                sent,
                expected,
                code,
            } => write!(
                f,
                "only {sent} of {expected} key events were sent (OS error {code})"
            ),
            Self::Os { code } => {
                write!(f, "sending key events failed (OS error {code})")
            }
        }
    }
}

impl std::error::Error for OutputError {}

/// Plans the keys needed to type `text`, optionally followed by one Enter.
///
/// The text is taken exactly as given: no trimming, normalization or repair.
/// It must be `1..=MAX_TEXT_LEN` characters of printable ASCII `32..=126`;
/// anything else (empty, longer, control characters, newlines, non-ASCII)
/// is rejected. When `press_enter` is set, a single [`PlannedKey::Enter`]
/// is appended after the text.
pub fn plan_typing(text: &str, press_enter: bool) -> Result<Vec<PlannedKey>, OutputError> {
    if text.is_empty() {
        return Err(OutputError::Empty);
    }
    let mut plan = Vec::with_capacity(MAX_TEXT_LEN + 1);
    for (index, ch) in text.char_indices() {
        if !(' '..='~').contains(&ch) {
            return Err(OutputError::InvalidCharacter { index });
        }
        if plan.len() == MAX_TEXT_LEN {
            return Err(OutputError::TooLong);
        }
        // `ch` is ASCII here, so it is a single UTF-16 code unit.
        plan.push(PlannedKey::Unicode(ch as u16));
    }
    if press_enter {
        plan.push(PlannedKey::Enter);
    }
    Ok(plan)
}

/// Expands a plan into explicit key-down/key-up pairs, in the exact order
/// they must be sent: each key goes down, then up, before the next key.
pub fn expand_key_events(plan: &[PlannedKey]) -> Vec<KeyEvent> {
    let mut events = Vec::with_capacity(plan.len() * 2);
    for key in plan {
        events.push(KeyEvent {
            key: *key,
            transition: KeyTransition::Down,
        });
        events.push(KeyEvent {
            key: *key,
            transition: KeyTransition::Up,
        });
    }
    events
}

/// Types `text` into the currently focused window, followed by one Enter
/// when `press_enter` is set.
///
/// The text is validated with [`plan_typing`] first, so invalid input fails
/// with the same typed error on every platform. Only then does the platform
/// gate apply: outside 64-bit Windows a valid value yields
/// [`OutputError::Unsupported`] and nothing is typed.
///
/// Call this only after an explicit user action; see the module docs.
pub fn type_text(text: &str, press_enter: bool) -> Result<(), OutputError> {
    let plan = plan_typing(text, press_enter)?;
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        windows::send(&plan)
    }
    #[cfg(not(all(windows, target_pointer_width = "64")))]
    {
        let _ = plan;
        Err(OutputError::Unsupported)
    }
}

/// Minimal `SendInput` FFI for 64-bit Windows. Struct layouts mirror
/// `winuser.h` so no external bindings crate is needed; compile-time
/// assertions pin the sizes the ABI depends on.
#[cfg(all(windows, target_pointer_width = "64"))]
mod windows {
    use super::{KeyEvent, KeyTransition, OutputError, PlannedKey, VK_RETURN};

    /// `INPUT_KEYBOARD`: the event in an `INPUT` is a `KEYBDINPUT`.
    pub(super) const INPUT_KEYBOARD: u32 = 1;
    /// `KEYEVENTF_KEYUP`: the key is being released.
    pub(super) const KEYEVENTF_KEYUP: u32 = 0x0002;
    /// `KEYEVENTF_UNICODE`: `w_scan` holds a Unicode code unit and
    /// `w_vk` must be zero.
    pub(super) const KEYEVENTF_UNICODE: u32 = 0x0004;

    /// Mirror of `KEYBDINPUT` (winuser.h).
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct KeybdInput {
        pub(super) w_vk: u16,
        pub(super) w_scan: u16,
        pub(super) dw_flags: u32,
        pub(super) time: u32,
        pub(super) dw_extra_info: usize,
    }

    /// Mirror of `MOUSEINPUT` (winuser.h). Never sent; it exists so the
    /// `INPUT` union has the ABI-correct size.
    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    pub(super) struct MouseInput {
        pub(super) dx: i32,
        pub(super) dy: i32,
        pub(super) mouse_data: u32,
        pub(super) dw_flags: u32,
        pub(super) time: u32,
        pub(super) dw_extra_info: usize,
    }

    /// Mirror of `HARDWAREINPUT` (winuser.h). Never sent; union member.
    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    pub(super) struct HardwareInput {
        pub(super) u_msg: u32,
        pub(super) w_param_l: u16,
        pub(super) w_param_h: u16,
    }

    /// The anonymous union inside `INPUT`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) union InputUnion {
        pub(super) mi: MouseInput,
        pub(super) ki: KeybdInput,
        pub(super) hi: HardwareInput,
    }

    /// Mirror of `INPUT` (winuser.h).
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct Input {
        pub(super) r#type: u32,
        pub(super) u: InputUnion,
    }

    // ABI layout on 64-bit Windows: INPUT is 40 bytes (4-byte type,
    // 4 bytes of padding, then the 32-byte MOUSEINPUT-sized union).
    // SendInput rejects the call when cbSize does not match, so pin
    // every size, alignment and offset the conversion relies on.
    const _: () = assert!(std::mem::size_of::<Input>() == 40);
    const _: () = assert!(std::mem::align_of::<Input>() == 8);
    const _: () = assert!(std::mem::offset_of!(Input, u) == 8);
    const _: () = assert!(std::mem::size_of::<KeybdInput>() == 24);
    const _: () = assert!(std::mem::align_of::<KeybdInput>() == 8);
    const _: () = assert!(std::mem::offset_of!(KeybdInput, w_vk) == 0);
    const _: () = assert!(std::mem::offset_of!(KeybdInput, w_scan) == 2);
    const _: () = assert!(std::mem::offset_of!(KeybdInput, dw_flags) == 4);
    const _: () = assert!(std::mem::offset_of!(KeybdInput, time) == 8);
    const _: () = assert!(std::mem::offset_of!(KeybdInput, dw_extra_info) == 16);
    const _: () = assert!(std::mem::size_of::<MouseInput>() == 32);
    const _: () = assert!(std::mem::size_of::<InputUnion>() == 32);

    #[link(name = "user32")]
    unsafe extern "system" {
        /// `SendInput` from user32; see the module docs for the reference.
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    fn keyboard_input(event: KeyEvent) -> Input {
        let up = u32::from(event.transition == KeyTransition::Up) * KEYEVENTF_KEYUP;
        let ki = match event.key {
            PlannedKey::Unicode(unit) => KeybdInput {
                w_vk: 0,
                w_scan: unit,
                dw_flags: KEYEVENTF_UNICODE | up,
                time: 0,
                dw_extra_info: 0,
            },
            PlannedKey::Enter => KeybdInput {
                w_vk: VK_RETURN,
                w_scan: 0,
                dw_flags: up,
                time: 0,
                dw_extra_info: 0,
            },
            PlannedKey::Virtual(vk) => KeybdInput {
                w_vk: vk,
                w_scan: 0,
                dw_flags: up,
                time: 0,
                dw_extra_info: 0,
            },
        };
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion { ki },
        }
    }

    pub(super) fn send(plan: &[PlannedKey]) -> Result<(), OutputError> {
        let inputs: Vec<Input> = super::expand_key_events(plan)
            .into_iter()
            .map(keyboard_input)
            .collect();
        let expected = inputs.len();
        // SAFETY: `inputs.as_ptr()` points to `expected` initialized
        // `Input` values that outlive the call, the count is bounded by
        // the planner to at most 98 events so the `u32` cast cannot
        // truncate, and `cb_size` is exactly `size_of::<Input>()` (40,
        // pinned by the const assertions above), which is what SendInput
        // requires. SendInput copies the events synchronously and does
        // not retain the pointer.
        let sent = unsafe {
            SendInput(
                expected as u32,
                inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        } as usize;
        if sent == expected {
            return Ok(());
        }
        // SAFETY: GetLastError takes no arguments and only reads the
        // calling thread's last-error slot; it is read immediately after
        // SendInput, before any other call can overwrite it. It stays 0
        // when UIPI blocked the injection, per the SendInput docs.
        let code = unsafe { GetLastError() };
        if sent == 0 {
            Err(OutputError::Os { code })
        } else {
            Err(OutputError::Partial {
                sent,
                expected,
                code,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // NOTE: tests never call `type_text` with valid input on 64-bit
    // Windows, because that would type into whatever window has focus on
    // the machine running the tests. Validation paths are safe to call
    // because they fail before any OS call is made.

    #[test]
    fn digits_keep_leading_zeros() {
        let plan = plan_typing("00700", false).unwrap();
        assert_eq!(
            plan,
            [
                PlannedKey::Unicode(u16::from(b'0')),
                PlannedKey::Unicode(u16::from(b'0')),
                PlannedKey::Unicode(u16::from(b'7')),
                PlannedKey::Unicode(u16::from(b'0')),
                PlannedKey::Unicode(u16::from(b'0')),
            ]
        );
    }

    #[test]
    fn alphanumeric_and_printable_boundaries() {
        // Space (32) and tilde (126) are the inclusive ends of the range.
        let text = " Az09-._~";
        let plan = plan_typing(text, false).unwrap();
        let units: Vec<u16> = plan
            .iter()
            .map(|key| match key {
                PlannedKey::Unicode(unit) => *unit,
                other => panic!("unexpected key {other:?}"),
            })
            .collect();
        assert_eq!(units, text.encode_utf16().collect::<Vec<_>>());
    }

    #[test]
    fn rejects_empty_even_with_enter() {
        assert_eq!(plan_typing("", false), Err(OutputError::Empty));
        assert_eq!(plan_typing("", true), Err(OutputError::Empty));
        assert_eq!(type_text("", true), Err(OutputError::Empty));
    }

    #[test]
    fn accepts_48_and_rejects_49() {
        let ok = "a".repeat(MAX_TEXT_LEN);
        assert_eq!(plan_typing(&ok, false).unwrap().len(), MAX_TEXT_LEN);
        let long = "a".repeat(MAX_TEXT_LEN + 1);
        assert_eq!(plan_typing(&long, false), Err(OutputError::TooLong));
        assert_eq!(plan_typing(&long, true), Err(OutputError::TooLong));
    }

    #[test]
    fn enter_does_not_count_against_the_limit() {
        let ok = "9".repeat(MAX_TEXT_LEN);
        let plan = plan_typing(&ok, true).unwrap();
        assert_eq!(plan.len(), MAX_TEXT_LEN + 1);
        assert_eq!(plan[MAX_TEXT_LEN], PlannedKey::Enter);
    }

    #[test]
    fn rejects_newlines_and_controls_with_index() {
        for (text, index) in [
            ("AB\nCD", 2),
            ("AB\r", 2),
            ("A\tB", 1),
            ("\u{0}", 0),
            ("XY\u{1b}", 2),
            ("XY\u{7f}", 2),
        ] {
            assert_eq!(
                plan_typing(text, false),
                Err(OutputError::InvalidCharacter { index }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn rejects_non_ascii_with_index() {
        for (text, index) in [
            ("ñ", 0),
            ("ABñ", 2),
            ("😀", 0),
            ("12😀", 2),
            ("１２３", 0),
            ("niño", 2),
        ] {
            assert_eq!(
                plan_typing(text, false),
                Err(OutputError::InvalidCharacter { index }),
                "{text:?}"
            );
        }
        assert_eq!(
            type_text("ñ", false),
            Err(OutputError::InvalidCharacter { index: 0 })
        );
    }

    #[test]
    fn enter_only_when_requested_once_at_the_end() {
        let without = plan_typing("123", false).unwrap();
        assert!(!without.contains(&PlannedKey::Enter));

        let with = plan_typing("123", true).unwrap();
        assert_eq!(with.last(), Some(&PlannedKey::Enter));
        assert_eq!(
            with.iter().filter(|key| **key == PlannedKey::Enter).count(),
            1
        );
        assert_eq!(&with[..3], &without[..]);
    }

    #[test]
    fn planner_never_emits_virtual_keys() {
        let plan = plan_typing("Abc 123!", true).unwrap();
        assert!(
            plan.iter()
                .all(|key| !matches!(key, PlannedKey::Virtual(_)))
        );
    }

    #[test]
    fn expansion_is_down_then_up_per_key() {
        let plan = plan_typing("A1", true).unwrap();
        assert_eq!(
            expand_key_events(&plan),
            [
                KeyEvent {
                    key: PlannedKey::Unicode(u16::from(b'A')),
                    transition: KeyTransition::Down,
                },
                KeyEvent {
                    key: PlannedKey::Unicode(u16::from(b'A')),
                    transition: KeyTransition::Up,
                },
                KeyEvent {
                    key: PlannedKey::Unicode(u16::from(b'1')),
                    transition: KeyTransition::Down,
                },
                KeyEvent {
                    key: PlannedKey::Unicode(u16::from(b'1')),
                    transition: KeyTransition::Up,
                },
                KeyEvent {
                    key: PlannedKey::Enter,
                    transition: KeyTransition::Down,
                },
                KeyEvent {
                    key: PlannedKey::Enter,
                    transition: KeyTransition::Up,
                },
            ]
        );
        assert!(expand_key_events(&[]).is_empty());
    }

    #[test]
    fn expansion_models_virtual_keys() {
        assert_eq!(
            expand_key_events(&[PlannedKey::Virtual(VK_RETURN)]),
            [
                KeyEvent {
                    key: PlannedKey::Virtual(VK_RETURN),
                    transition: KeyTransition::Down,
                },
                KeyEvent {
                    key: PlannedKey::Virtual(VK_RETURN),
                    transition: KeyTransition::Up,
                },
            ]
        );
    }

    #[test]
    fn error_messages_name_the_failure() {
        assert!(OutputError::Empty.to_string().contains("empty"));
        assert!(OutputError::TooLong.to_string().contains("48"));
        let invalid = OutputError::InvalidCharacter { index: 3 }.to_string();
        assert!(invalid.contains('3'));
        assert!(
            OutputError::Unsupported
                .to_string()
                .contains("not supported")
        );
        let partial = OutputError::Partial {
            sent: 2,
            expected: 6,
            code: 5,
        }
        .to_string();
        assert!(partial.contains('2') && partial.contains('6'));
        assert!(OutputError::Os { code: 5 }.to_string().contains('5'));
    }

    #[test]
    fn vk_return_is_the_documented_code() {
        assert_eq!(VK_RETURN, 0x0D);
    }

    #[cfg(not(all(windows, target_pointer_width = "64")))]
    #[test]
    fn valid_input_is_unsupported_off_64_bit_windows() {
        assert_eq!(type_text("123", true), Err(OutputError::Unsupported));
    }

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn win64_ffi_layout_and_flag_values() {
        use super::windows::{
            INPUT_KEYBOARD, Input, InputUnion, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, KeybdInput,
            MouseInput,
        };
        assert_eq!(std::mem::size_of::<Input>(), 40);
        assert_eq!(std::mem::align_of::<Input>(), 8);
        assert_eq!(std::mem::offset_of!(Input, u), 8);
        assert_eq!(std::mem::size_of::<KeybdInput>(), 24);
        assert_eq!(std::mem::align_of::<KeybdInput>(), 8);
        assert_eq!(std::mem::offset_of!(KeybdInput, w_vk), 0);
        assert_eq!(std::mem::offset_of!(KeybdInput, w_scan), 2);
        assert_eq!(std::mem::offset_of!(KeybdInput, dw_flags), 4);
        assert_eq!(std::mem::offset_of!(KeybdInput, time), 8);
        assert_eq!(std::mem::offset_of!(KeybdInput, dw_extra_info), 16);
        assert_eq!(std::mem::size_of::<MouseInput>(), 32);
        assert_eq!(std::mem::size_of::<InputUnion>(), 32);
        assert_eq!(INPUT_KEYBOARD, 1);
        assert_eq!(KEYEVENTF_KEYUP, 0x0002);
        assert_eq!(KEYEVENTF_UNICODE, 0x0004);
    }
}
