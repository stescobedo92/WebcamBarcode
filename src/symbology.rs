//! Additional 1D symbologies: Code 128 Set B (alphanumeric text), EAN-13,
//! Code 39, and a strict GS1-128 subset (AIs 01, 10, 21).
//!
//! Every encoder returns one `Vec<bool>` module row (`true` is a black
//! module) that already includes the quiet zones declared by the
//! `*_QUIET_ZONE*` constants. All input validation is fail-closed: input is
//! never trimmed, normalized, or repaired.
//!
//! QR Code is intentionally not implemented here: it requires a dedicated
//! encoder (Reed-Solomon, masking) that has no offline crate in this
//! workspace, and it must not be simulated.
//!
//! Public sources for the tables below:
//! - Code 128 (ISO/IEC 15417): symbol widths are reused from
//!   `crate::barcode::WIDTHS`; start values and the modulo-103 checksum per
//!   https://en.wikipedia.org/wiki/Code_128
//! - EAN-13 (ISO/IEC 15420): L/G/R patterns, first-digit parity and the GS1
//!   modulo-10 check digit per
//!   https://en.wikipedia.org/wiki/International_Article_Number ; quiet
//!   zones 11X left / 7X right per GS1 General Specifications (see
//!   https://www.gs1.org/docs/barcodes/GSCN-23-112-MagFactor.pdf)
//! - Code 39 (ISO/IEC 16388): wide/narrow element table per
//!   https://www.technoriversoft.com/Code39Barcode.html and modulo-43 check
//!   values per https://en.wikipedia.org/wiki/Code_39
//! - GS1-128: AI formats (01 = N14 with check digit, 10/21 = X..20), the
//!   leading FNC1 and the 48 data-character limit per the GS1 General
//!   Specifications (see https://www.gs1.org/docs/barcodes/GSCN_20-044_CodeSetC.pdf)

use crate::barcode::WIDTHS;
use std::fmt;

/// Typed failure for every encoder in this module. Encoding never proceeds
/// on invalid input; there is no partial or "best effort" output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SymbologyError {
    /// The input text (or GS1 element list) was empty.
    EmptyInput,
    /// The input exceeded an application or symbology length limit.
    TooLong { max: usize, actual: usize },
    /// The input did not have the exact length the format requires.
    InvalidLength { expected: usize, actual: usize },
    /// A character outside the symbology character set. `index` is the byte
    /// index of the first offending character in the original string.
    InvalidCharacter { character: char, index: usize },
    /// A check digit present in the input did not match the computed one.
    InvalidCheckDigit { expected: u8, actual: u8 },
    /// A GS1 Application Identifier outside the supported subset {01, 10, 21}.
    UnsupportedAi { ai: String },
    /// The same GS1 Application Identifier appeared twice in one symbol.
    DuplicateAi { ai: &'static str },
}

impl fmt::Display for SymbologyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => write!(f, "input is empty"),
            Self::TooLong { max, actual } => {
                write!(f, "input has {actual} characters, maximum is {max}")
            }
            Self::InvalidLength { expected, actual } => {
                write!(
                    f,
                    "input must be exactly {expected} characters, got {actual}"
                )
            }
            Self::InvalidCharacter { character, index } => {
                write!(f, "invalid character {character:?} at byte index {index}")
            }
            Self::InvalidCheckDigit { expected, actual } => {
                write!(f, "invalid check digit: expected {expected}, got {actual}")
            }
            Self::UnsupportedAi { ai } => {
                write!(f, "unsupported GS1 application identifier: {ai:?}")
            }
            Self::DuplicateAi { ai } => {
                write!(f, "duplicate GS1 application identifier: {ai}")
            }
        }
    }
}

impl std::error::Error for SymbologyError {}

fn first_invalid(text: &str, allowed: impl Fn(char) -> bool) -> Option<SymbologyError> {
    text.char_indices()
        .find(|(_, c)| !allowed(*c))
        .map(|(index, character)| SymbologyError::InvalidCharacter { character, index })
}

/// Shared validation for fixed-length digit strings (charset, then exact
/// length). Mirrors `crate::number::Digits` ordering: characters first.
fn validate_digits_exact(text: &str, expected: usize) -> Result<(), SymbologyError> {
    if text.is_empty() {
        return Err(SymbologyError::EmptyInput);
    }
    if let Some(error) = first_invalid(text, |c| c.is_ascii_digit()) {
        return Err(error);
    }
    if text.len() != expected {
        return Err(SymbologyError::InvalidLength {
            expected,
            actual: text.len(),
        });
    }
    Ok(())
}

/// GS1 modulo-10 check digit over digit bytes that exclude the check digit:
/// from the rightmost data digit, weights alternate 3, 1, 3, 1, ...
fn gs1_mod10_check_digit(digits: &[u8]) -> u8 {
    debug_assert!(digits.iter().all(u8::is_ascii_digit));
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    ((10 - sum % 10) % 10) as u8
}

// ---------------------------------------------------------------------------
// Code 128 Set B
// ---------------------------------------------------------------------------

/// Quiet zone, in modules, on each side of a Code 128 / GS1-128 symbol.
/// ISO/IEC 15417 requires at least 10X.
pub const CODE128_QUIET_ZONE: usize = 10;

/// Maximum characters in a [`CodeText`]. Bounded to the same 48 characters
/// as `crate::number::MAX_DIGITS` so every symbology in this application
/// shares one label-width budget: a full Code 128 Set B symbol then needs at
/// most 2*10 + 51*11 + 2 = 583 modules. Code 128 itself has no fixed limit;
/// this is the application's fail-closed limit.
pub const MAX_CODE_TEXT_LEN: usize = crate::number::MAX_DIGITS;

const CODE128_START_B: usize = 104;
const CODE128_START_C: usize = 105;
const CODE128_STOP: usize = 106;
const CODE128_FNC1: usize = 102;
const CODE128_CODE_B: usize = 100; // "Code B" while in Set C.
const CODE128_CODE_C: usize = 99; // "Code C" while in Set B.

/// Text validated for Code 128 Set B: printable ASCII (32..=126) only, the
/// exact string is kept, including leading/trailing spaces. This is the only
/// type [`encode_code128_b`] accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeText(String);

impl CodeText {
    pub fn parse(text: &str) -> Result<Self, SymbologyError> {
        if text.is_empty() {
            return Err(SymbologyError::EmptyInput);
        }
        // Set B covers ASCII 32..=126. Byte-wise checking also rejects every
        // non-ASCII character, whose UTF-8 bytes are all above 126.
        if let Some(error) = first_invalid(text, |c| (' '..='~').contains(&c)) {
            return Err(error);
        }
        let actual = text.chars().count();
        if actual > MAX_CODE_TEXT_LEN {
            return Err(SymbologyError::TooLong {
                max: MAX_CODE_TEXT_LEN,
                actual,
            });
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Symbol values for `text` in Set B: Start B (104), one value per character
/// (`ascii - 32`), the modulo-103 checksum, and Stop (106).
fn code128_b_symbols(text: &CodeText) -> Vec<usize> {
    let mut codes = Vec::with_capacity(text.0.len() + 3);
    codes.push(CODE128_START_B);
    codes.extend(text.0.bytes().map(|b| usize::from(b - b' ')));
    push_code128_checksum_and_stop(&mut codes);
    codes
}

fn push_code128_checksum_and_stop(codes: &mut Vec<usize>) {
    let checksum = codes
        .iter()
        .enumerate()
        .map(|(i, n)| i.max(1) * n)
        .sum::<usize>()
        % 103;
    codes.extend([checksum, CODE128_STOP]);
}

/// Renders Code 128 symbol values through `crate::barcode::WIDTHS`, wrapped
/// in `quiet` blank modules on each side.
fn code128_modules(codes: &[usize], quiet: usize) -> Vec<bool> {
    let mut modules = Vec::with_capacity(2 * quiet + codes.len() * 11 + 2);
    modules.resize(quiet, false);
    for &code in codes {
        for (index, width) in WIDTHS[code].bytes().enumerate() {
            modules.extend(std::iter::repeat_n(
                index % 2 == 0,
                usize::from(width - b'0'),
            ));
        }
    }
    modules.resize(modules.len() + quiet, false);
    modules
}

/// Encodes validated text as Code 128 Set B, including both quiet zones.
pub fn encode_code128_b(text: &CodeText) -> Vec<bool> {
    code128_modules(&code128_b_symbols(text), CODE128_QUIET_ZONE)
}

// ---------------------------------------------------------------------------
// EAN-13
// ---------------------------------------------------------------------------

/// EAN-13 quiet zones in modules: 11X on the left, 7X on the right.
pub const EAN13_LEFT_QUIET_ZONE: usize = 11;
/// See [`EAN13_LEFT_QUIET_ZONE`].
pub const EAN13_RIGHT_QUIET_ZONE: usize = 7;
/// Modules in the EAN-13 symbol itself (guards included, quiet zones not).
pub const EAN13_SYMBOL_MODULES: usize = 95;

// 7-module digit patterns ('1' is a black module): L (odd parity), G (even
// parity) and R (complement of L). Indexed by digit value.
const EAN_L: [&str; 10] = [
    "0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011",
    "0110111", "0001011",
];
const EAN_G: [&str; 10] = [
    "0100111", "0110011", "0011011", "0100001", "0011101", "0111001", "0000101", "0010001",
    "0001001", "0010111",
];
const EAN_R: [&str; 10] = [
    "1110010", "1100110", "1101100", "1000010", "1011100", "1001110", "1010000", "1000100",
    "1001000", "1110100",
];
// Left-half L/G pattern for digits 2..=7, selected by the first digit,
// which has no bars of its own. Indexed by the first digit.
const EAN_PARITY: [&[u8; 6]; 10] = [
    b"LLLLLL", b"LLGLGG", b"LLGGLG", b"LLGGGL", b"LGLLGG", b"LGGLLG", b"LGGGLL", b"LGLGLG",
    b"LGLGGL", b"LGGLGL",
];

/// Check digit for the first 12 digits of an EAN-13 (GS1 modulo-10).
pub fn ean13_check_digit(first12: &str) -> Result<u8, SymbologyError> {
    validate_digits_exact(first12, 12)?;
    Ok(gs1_mod10_check_digit(first12.as_bytes()))
}

/// The complete 13-digit EAN for the first 12 digits (check digit appended).
pub fn complete_ean13(first12: &str) -> Result<String, SymbologyError> {
    let check = ean13_check_digit(first12)?;
    Ok(format!("{first12}{check}"))
}

/// Verifies a complete 13-digit EAN: charset, exact length and check digit.
pub fn verify_ean13(ean13: &str) -> Result<(), SymbologyError> {
    validate_digits_exact(ean13, 13)?;
    let expected = gs1_mod10_check_digit(&ean13.as_bytes()[..12]);
    let actual = ean13.as_bytes()[12] - b'0';
    if actual != expected {
        return Err(SymbologyError::InvalidCheckDigit { expected, actual });
    }
    Ok(())
}

fn push_ean_pattern(modules: &mut Vec<bool>, pattern: &str) {
    modules.extend(pattern.bytes().map(|b| b == b'1'));
}

/// Encodes the first 12 digits of an EAN-13; the check digit is computed
/// here, so a 13-digit input is rejected with `InvalidLength`. Use
/// [`verify_ean13`] first if the input already carries a check digit.
/// The result includes both (asymmetric) quiet zones.
pub fn encode_ean13(first12: &str) -> Result<Vec<bool>, SymbologyError> {
    let full = complete_ean13(first12)?;
    let digits: Vec<usize> = full.bytes().map(|b| usize::from(b - b'0')).collect();
    let mut modules =
        Vec::with_capacity(EAN13_LEFT_QUIET_ZONE + EAN13_SYMBOL_MODULES + EAN13_RIGHT_QUIET_ZONE);
    modules.resize(EAN13_LEFT_QUIET_ZONE, false);
    push_ean_pattern(&mut modules, "101");
    for (i, &digit) in digits[1..7].iter().enumerate() {
        let pattern = if EAN_PARITY[digits[0]][i] == b'L' {
            EAN_L[digit]
        } else {
            EAN_G[digit]
        };
        push_ean_pattern(&mut modules, pattern);
    }
    push_ean_pattern(&mut modules, "01010");
    for &digit in &digits[7..13] {
        push_ean_pattern(&mut modules, EAN_R[digit]);
    }
    push_ean_pattern(&mut modules, "101");
    modules.resize(modules.len() + EAN13_RIGHT_QUIET_ZONE, false);
    Ok(modules)
}

// ---------------------------------------------------------------------------
// Code 39
// ---------------------------------------------------------------------------

/// Quiet zone, in modules, on each side of a Code 39 symbol (at least 10X).
pub const CODE39_QUIET_ZONE: usize = 10;
/// Application length limit for Code 39 data. Code 39 is variable-length in
/// the standard; the application caps it at the shared 48-character budget
/// (see [`MAX_CODE_TEXT_LEN`]) so a symbol stays within the label width.
pub const MAX_CODE39_TEXT_LEN: usize = MAX_CODE_TEXT_LEN;
/// Width of a Code 39 wide element in modules. Narrow elements are one
/// module, so the wide/narrow ratio is 3:1, at the top of the 2.0..=3.0
/// range ISO/IEC 16388 allows; inter-character gaps are one narrow module.
pub const CODE39_WIDE_MODULES: usize = 3;

// Character values 0..=42 for the modulo-43 checksum, in value order.
const CODE39_CHARSET: &[u8; 43] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%";
// Element widths (bar, space, ..., bar; 1 = narrow, 3 = wide) in the same
// order as CODE39_CHARSET. Each character has exactly three wide elements.
#[rustfmt::skip]
const CODE39_WIDTHS: [&str; 43] = [
    "111331311", "311311113", "113311113", "313311111", "111331113", // 0-4
    "311331111", "113331111", "111311313", "311311311", "113311311", // 5-9
    "311113113", "113113113", "313113111", "111133113", "311133111", // A-E
    "113133111", "111113313", "311113311", "113113311", "111133311", // F-J
    "311111133", "113111133", "313111131", "111131133", "311131131", // K-O
    "113131131", "111111333", "311111331", "113111331", "111131331", // P-T
    "331111113", "133111113", "333111111", "131131113", "331131111", // U-Y
    "133131111", "131111313", "331111311", "133111311", "131313111", // Z - . SP $
    "131311131", "131113131", "111313131",                           // / + %
];
// Start/stop character '*'. It is not part of the data charset: a '*' in
// user input is rejected so data can never forge a start/stop character.
const CODE39_STAR_WIDTHS: &str = "131131311";

/// Character-value indices for validated Code 39 data text.
fn code39_values(text: &str) -> Result<Vec<usize>, SymbologyError> {
    if text.is_empty() {
        return Err(SymbologyError::EmptyInput);
    }
    if let Some(error) = first_invalid(text, |c| {
        c.is_ascii() && CODE39_CHARSET.contains(&(c as u8))
    }) {
        return Err(error);
    }
    let actual = text.chars().count();
    if actual > MAX_CODE39_TEXT_LEN {
        return Err(SymbologyError::TooLong {
            max: MAX_CODE39_TEXT_LEN,
            actual,
        });
    }
    Ok(text
        .bytes()
        .map(|b| {
            CODE39_CHARSET
                .iter()
                .position(|&c| c == b)
                .expect("charset validated above")
        })
        .collect())
}

/// The optional modulo-43 check character for Code 39 data text: the
/// character whose value is the sum of the data values modulo 43.
pub fn code39_check_char(text: &str) -> Result<char, SymbologyError> {
    let values = code39_values(text)?;
    let check = values.iter().sum::<usize>() % 43;
    Ok(CODE39_CHARSET[check] as char)
}

/// Encodes Code 39 data between start/stop '*' characters, with one narrow
/// inter-character gap between every pair of characters. When
/// `include_checksum` is true, the modulo-43 check character is appended to
/// the data before the stop character; the caller must make that explicit
/// because scanners have to be configured to expect it. The result includes
/// both quiet zones.
pub fn encode_code39(text: &str, include_checksum: bool) -> Result<Vec<bool>, SymbologyError> {
    let mut values = code39_values(text)?;
    if include_checksum {
        values.push(values.iter().sum::<usize>() % 43);
    }
    // One character is 6 narrow + 3 wide elements = 15 modules.
    let symbol_modules = (values.len() + 2) * 15 + (values.len() + 1);
    let mut modules = Vec::with_capacity(2 * CODE39_QUIET_ZONE + symbol_modules);
    modules.resize(CODE39_QUIET_ZONE, false);
    let mut characters = std::iter::once(CODE39_STAR_WIDTHS)
        .chain(values.iter().map(|&v| CODE39_WIDTHS[v]))
        .chain(std::iter::once(CODE39_STAR_WIDTHS))
        .peekable();
    while let Some(widths) = characters.next() {
        for (index, width) in widths.bytes().enumerate() {
            modules.extend(std::iter::repeat_n(
                index % 2 == 0,
                usize::from(width - b'0'),
            ));
        }
        if characters.peek().is_some() {
            modules.push(false); // Inter-character gap: one narrow space.
        }
    }
    modules.resize(modules.len() + CODE39_QUIET_ZONE, false);
    Ok(modules)
}

// ---------------------------------------------------------------------------
// GS1-128 (strict subset: AIs 01, 10, 21)
// ---------------------------------------------------------------------------

/// Quiet zone, in modules, on each side of a GS1-128 symbol (as Code 128).
pub const GS1_128_QUIET_ZONE: usize = CODE128_QUIET_ZONE;
/// Maximum data characters in one GS1-128 symbol, counting AIs and FNC1
/// separators, excluding start, the leading FNC1, check and stop characters.
pub const MAX_GS1_DATA_CHARS: usize = 48;
/// Maximum length of the variable-length AI 10 / AI 21 data fields.
pub const MAX_GS1_VARIABLE_LEN: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AiKind {
    Gtin,
    Batch,
    Serial,
}

impl AiKind {
    fn ai(self) -> &'static str {
        match self {
            Self::Gtin => "01",
            Self::Batch => "10",
            Self::Serial => "21",
        }
    }

    fn is_variable_length(self) -> bool {
        self != Self::Gtin
    }
}

/// One validated GS1 element string. It can only be built through the
/// constructors, each of which validates the value for its AI; encoding
/// validates again before producing any modules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gs1Element {
    kind: AiKind,
    value: String,
}

impl Gs1Element {
    /// Builds an element from an AI string. Any AI outside {01, 10, 21} is
    /// rejected with `UnsupportedAi`; a supported AI still has its value
    /// fully validated before this returns.
    pub fn new(ai: &str, value: &str) -> Result<Self, SymbologyError> {
        match ai {
            "01" => Self::gtin14(value),
            "10" => Self::batch(value),
            "21" => Self::serial(value),
            other => Err(SymbologyError::UnsupportedAi {
                ai: other.to_owned(),
            }),
        }
    }

    /// AI (01): a GTIN-14, exactly 14 digits whose last digit must be the
    /// GS1 modulo-10 check digit of the first 13.
    pub fn gtin14(value: &str) -> Result<Self, SymbologyError> {
        validate_gtin14(value)?;
        Ok(Self {
            kind: AiKind::Gtin,
            value: value.to_owned(),
        })
    }

    /// AI (10): batch or lot number, 1..=20 ASCII alphanumeric characters.
    pub fn batch(value: &str) -> Result<Self, SymbologyError> {
        validate_gs1_variable(value)?;
        Ok(Self {
            kind: AiKind::Batch,
            value: value.to_owned(),
        })
    }

    /// AI (21): serial number, 1..=20 ASCII alphanumeric characters.
    pub fn serial(value: &str) -> Result<Self, SymbologyError> {
        validate_gs1_variable(value)?;
        Ok(Self {
            kind: AiKind::Serial,
            value: value.to_owned(),
        })
    }

    pub fn ai(&self) -> &'static str {
        self.kind.ai()
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    fn validate(&self) -> Result<(), SymbologyError> {
        match self.kind {
            AiKind::Gtin => validate_gtin14(&self.value),
            AiKind::Batch | AiKind::Serial => validate_gs1_variable(&self.value),
        }
    }
}

fn validate_gtin14(value: &str) -> Result<(), SymbologyError> {
    validate_digits_exact(value, 14)?;
    let expected = gs1_mod10_check_digit(&value.as_bytes()[..13]);
    let actual = value.as_bytes()[13] - b'0';
    if actual != expected {
        return Err(SymbologyError::InvalidCheckDigit { expected, actual });
    }
    Ok(())
}

/// Variable AI fields accept the strict alphanumeric subset (A-Z, a-z, 0-9)
/// of the GS1 character set for X fields: anything else, including GS1
/// punctuation this subset does not use, is rejected rather than passed
/// through unvalidated.
fn validate_gs1_variable(value: &str) -> Result<(), SymbologyError> {
    if value.is_empty() {
        return Err(SymbologyError::EmptyInput);
    }
    if let Some(error) = first_invalid(value, |c| c.is_ascii_alphanumeric()) {
        return Err(error);
    }
    let actual = value.chars().count();
    if actual > MAX_GS1_VARIABLE_LEN {
        return Err(SymbologyError::TooLong {
            max: MAX_GS1_VARIABLE_LEN,
            actual,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gs1Token {
    Fnc1,
    Byte(u8),
}

/// FNC1, then each element string, with an FNC1 separator after every
/// variable-length element that is not last. Callers validate first.
fn gs1_tokens(elements: &[Gs1Element]) -> Vec<Gs1Token> {
    let mut tokens = Vec::new();
    tokens.push(Gs1Token::Fnc1);
    for (index, element) in elements.iter().enumerate() {
        tokens.extend(element.ai().bytes().map(Gs1Token::Byte));
        tokens.extend(element.value.bytes().map(Gs1Token::Byte));
        if element.kind.is_variable_length() && index + 1 < elements.len() {
            tokens.push(Gs1Token::Fnc1);
        }
    }
    tokens
}

fn gs1_digit_run(tokens: &[Gs1Token], from: usize) -> usize {
    tokens
        .get(from..)
        .unwrap_or(&[])
        .iter()
        .take_while(|t| matches!(t, Gs1Token::Byte(b) if b.is_ascii_digit()))
        .count()
}

/// Symbol values for a GS1 token stream that starts with FNC1. Set C is used
/// for digit runs of 4 or more; everything else goes through Set B. FNC1
/// (102) is encodable in both sets, so separators never force a set switch.
fn gs1_symbols(tokens: &[Gs1Token]) -> Vec<usize> {
    let mut in_set_c = gs1_digit_run(tokens, 1) >= 4;
    let mut codes = Vec::with_capacity(tokens.len() + 4);
    codes.push(if in_set_c {
        CODE128_START_C
    } else {
        CODE128_START_B
    });
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            Gs1Token::Fnc1 => {
                codes.push(CODE128_FNC1);
                i += 1;
            }
            Gs1Token::Byte(byte) => {
                if in_set_c {
                    match (byte, tokens.get(i + 1)) {
                        (hi, Some(&Gs1Token::Byte(lo)))
                            if hi.is_ascii_digit() && lo.is_ascii_digit() =>
                        {
                            codes.push(usize::from(10 * (hi - b'0') + lo - b'0'));
                            i += 2;
                        }
                        _ => {
                            codes.push(CODE128_CODE_B);
                            in_set_c = false;
                        }
                    }
                } else {
                    let run = gs1_digit_run(tokens, i);
                    if run >= 4 && run % 2 == 1 {
                        // Encode one digit in Set B so the rest pairs up in C.
                        codes.push(usize::from(byte - b' '));
                        i += 1;
                        codes.push(CODE128_CODE_C);
                        in_set_c = true;
                    } else if run >= 4 {
                        codes.push(CODE128_CODE_C);
                        in_set_c = true;
                    } else {
                        codes.push(usize::from(byte - b' '));
                        i += 1;
                    }
                }
            }
        }
    }
    push_code128_checksum_and_stop(&mut codes);
    codes
}

/// Encodes a GS1-128 symbol from validated elements, in the given order:
/// Start C (or B), FNC1, the element strings, an FNC1 separator after every
/// variable-length AI that is not last, the modulo-103 check character and
/// the stop character. Every element is re-validated here — nothing is
/// encoded without validation — and duplicate AIs and symbols longer than
/// 48 data characters are rejected. The result includes both quiet zones.
pub fn encode_gs1_128(elements: &[Gs1Element]) -> Result<Vec<bool>, SymbologyError> {
    if elements.is_empty() {
        return Err(SymbologyError::EmptyInput);
    }
    let mut data_chars = 0usize;
    for (index, element) in elements.iter().enumerate() {
        element.validate()?;
        if elements[..index].iter().any(|e| e.kind == element.kind) {
            return Err(SymbologyError::DuplicateAi {
                ai: element.kind.ai(),
            });
        }
        data_chars += element.ai().len() + element.value.len();
        if element.kind.is_variable_length() && index + 1 < elements.len() {
            data_chars += 1;
        }
    }
    let tokens = gs1_tokens(elements);
    if data_chars > MAX_GS1_DATA_CHARS {
        return Err(SymbologyError::TooLong {
            max: MAX_GS1_DATA_CHARS,
            actual: data_chars,
        });
    }
    Ok(code128_modules(&gs1_symbols(&tokens), GS1_128_QUIET_ZONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(modules: &[bool]) -> String {
        modules
            .iter()
            .map(|&black| if black { '1' } else { '0' })
            .collect()
    }

    fn assert_quiet_zones(modules: &[bool], left: usize, right: usize) {
        assert!(modules.len() > left + right);
        assert!(modules[..left].iter().all(|&m| !m), "left quiet zone");
        assert!(
            modules[modules.len() - right..].iter().all(|&m| !m),
            "right quiet zone"
        );
        assert!(modules[left], "symbol must start with a black module");
        assert!(
            modules[modules.len() - right - 1],
            "symbol must end with a black module"
        );
    }

    #[test]
    fn code_text_accepts_exact_printable_ascii_only() {
        for text in [
            "A",
            " Hello, World! ",
            "~",
            " ",
            &"x".repeat(MAX_CODE_TEXT_LEN),
        ] {
            assert_eq!(CodeText::parse(text).unwrap().as_str(), text, "{text:?}");
        }
        assert_eq!(CodeText::parse(""), Err(SymbologyError::EmptyInput));
        assert_eq!(
            CodeText::parse(&"x".repeat(MAX_CODE_TEXT_LEN + 1)),
            Err(SymbologyError::TooLong {
                max: MAX_CODE_TEXT_LEN,
                actual: MAX_CODE_TEXT_LEN + 1,
            })
        );
        for (text, character, index) in [
            ("a\tb", '\t', 1),
            ("a\nb", '\n', 1),
            ("del\u{7f}", '\u{7f}', 3),
            ("caf\u{e9}", '\u{e9}', 3),
            ("\u{1}abc", '\u{1}', 0),
        ] {
            assert_eq!(
                CodeText::parse(text),
                Err(SymbologyError::InvalidCharacter { character, index }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn code128_b_known_symbol_vectors() {
        // Checksum: Start B (104) plus each value times its 1-based position,
        // modulo 103. "ABC": 104 + 33 + 2*34 + 3*35 = 310, 310 % 103 = 1.
        // "HELLO": 104 + 40 + 2*37 + 3*44 + 4*44 + 5*47 = 761, % 103 = 40.
        for (text, expected) in [
            ("ABC", &[104, 33, 34, 35, 1, 106][..]),
            ("HELLO", &[104, 40, 37, 44, 44, 47, 40, 106]),
            (" ", &[104, 0, 1, 106]),
            ("a", &[104, 65, 66, 106]),
            ("~", &[104, 94, 95, 106]),
        ] {
            let code = CodeText::parse(text).unwrap();
            assert_eq!(code128_b_symbols(&code), expected, "{text:?}");
            let modules = encode_code128_b(&code);
            // Every symbol is 11 modules except the 13-module stop.
            assert_eq!(
                modules.len(),
                2 * CODE128_QUIET_ZONE + (expected.len() - 1) * 11 + 13
            );
            assert_quiet_zones(&modules, CODE128_QUIET_ZONE, CODE128_QUIET_ZONE);
        }
    }

    #[test]
    fn ean13_check_digit_from_hand_formula() {
        // Real-world example EAN 4006381333931 (the worked example in
        // https://en.wikipedia.org/wiki/International_Article_Number).
        // First 12 digits 4 0 0 6 3 8 1 3 3 3 9 3 with weights 1,3,1,3,...:
        // 4 + 0 + 0 + 18 + 3 + 24 + 1 + 9 + 3 + 9 + 9 + 9 = 89, and the check
        // digit is (10 - 89 % 10) % 10 = 1.
        assert_eq!(ean13_check_digit("400638133393"), Ok(1));
        assert_eq!(complete_ean13("400638133393").unwrap(), "4006381333931");
        // GS1's other stock example: 590123412345 -> 83 weighted -> 7.
        assert_eq!(ean13_check_digit("590123412345"), Ok(7));
        assert_eq!(complete_ean13("590123412345").unwrap(), "5901234123457");
    }

    #[test]
    fn ean13_encoding_guards_parities_and_quiet_zones() {
        let modules = encode_ean13("400638133393").unwrap();
        assert_eq!(
            modules.len(),
            EAN13_LEFT_QUIET_ZONE + EAN13_SYMBOL_MODULES + EAN13_RIGHT_QUIET_ZONE
        );
        assert_quiet_zones(&modules, EAN13_LEFT_QUIET_ZONE, EAN13_RIGHT_QUIET_ZONE);
        let rendered = bits(&modules);
        let symbol = &rendered[EAN13_LEFT_QUIET_ZONE..][..EAN13_SYMBOL_MODULES];
        // First digit 4 selects LGLLGG for digits 0 0 6 3 8 1; the right half
        // 3 3 3 9 3 1 is always R. Patterns are the spec's literal bit rows.
        assert_eq!(
            symbol,
            concat!(
                "101", "0001101", "0100111", "0101111", "0111101", "0001001", "0110011", "01010",
                "1000010", "1000010", "1000010", "1110100", "1000010", "1100110", "101"
            )
        );

        // First digit 5 selects LGGLLG for digits 9 0 1 2 3 4.
        let modules = encode_ean13("590123412345").unwrap();
        let rendered = bits(&modules);
        let symbol = &rendered[EAN13_LEFT_QUIET_ZONE..][..EAN13_SYMBOL_MODULES];
        assert_eq!(
            symbol,
            concat!(
                "101", "0001011", "0100111", "0110011", "0010011", "0111101", "0011101", "01010",
                "1100110", "1101100", "1000010", "1011100", "1001110", "1000100", "101"
            )
        );
    }

    #[test]
    fn ean13_tables_keep_their_parity_invariants() {
        for digit in 0..10 {
            let blacks = |p: &str| p.bytes().filter(|&b| b == b'1').count();
            assert_eq!(blacks(EAN_L[digit]) % 2, 1, "L{digit} must be odd parity");
            assert_eq!(blacks(EAN_G[digit]) % 2, 0, "G{digit} must be even parity");
            // R is the complement of L; G is R reversed.
            let complement: String = EAN_L[digit]
                .chars()
                .map(|c| if c == '1' { '0' } else { '1' })
                .collect();
            assert_eq!(EAN_R[digit], complement, "R{digit}");
            let reversed: String = EAN_R[digit].chars().rev().collect();
            assert_eq!(EAN_G[digit], reversed, "G{digit}");
        }
    }

    #[test]
    fn ean13_rejects_bad_charset_length_and_check_digit() {
        assert_eq!(ean13_check_digit(""), Err(SymbologyError::EmptyInput));
        assert_eq!(
            ean13_check_digit("40063813339A"),
            Err(SymbologyError::InvalidCharacter {
                character: 'A',
                index: 11,
            })
        );
        assert_eq!(
            ean13_check_digit("40063813339"),
            Err(SymbologyError::InvalidLength {
                expected: 12,
                actual: 11,
            })
        );
        // encode_ean13 computes the check digit, so 13 digits are rejected.
        assert_eq!(
            encode_ean13("4006381333931"),
            Err(SymbologyError::InvalidLength {
                expected: 12,
                actual: 13,
            })
        );
        assert_eq!(verify_ean13("4006381333931"), Ok(()));
        assert_eq!(verify_ean13("5901234123457"), Ok(()));
        assert_eq!(
            verify_ean13("4006381333932"),
            Err(SymbologyError::InvalidCheckDigit {
                expected: 1,
                actual: 2,
            })
        );
        assert_eq!(
            verify_ean13("400638133393"),
            Err(SymbologyError::InvalidLength {
                expected: 13,
                actual: 12,
            })
        );
        assert!(matches!(
            verify_ean13("400638133393x"),
            Err(SymbologyError::InvalidCharacter { .. })
        ));
    }

    #[test]
    fn code39_table_invariants() {
        for (i, widths) in CODE39_WIDTHS
            .iter()
            .chain([&CODE39_STAR_WIDTHS])
            .enumerate()
        {
            assert_eq!(widths.len(), 9, "pattern {i} must have 9 elements");
            assert!(widths.bytes().all(|b| b == b'1' || b == b'3'));
            assert_eq!(
                widths.bytes().filter(|&b| b == b'3').count(),
                3,
                "pattern {i} must have exactly 3 wide elements"
            );
            assert_eq!(widths.bytes().map(|b| b - b'0').sum::<u8>(), 15);
            if i < CODE39_WIDTHS.len() {
                assert!(
                    !CODE39_WIDTHS[..i].contains(widths),
                    "duplicate pattern {i}"
                );
            }
        }
        assert!(!CODE39_WIDTHS.contains(&CODE39_STAR_WIDTHS));
        assert_eq!(CODE39_WIDE_MODULES, 3);
    }

    /// Expands Code 39 width patterns with a 1-module gap between them, the
    /// same layout `encode_code39` must produce after the quiet zone.
    fn code39_expected(patterns: &[&str]) -> String {
        let mut out = String::new();
        for (p, widths) in patterns.iter().enumerate() {
            if p > 0 {
                out.push('0');
            }
            for (i, width) in widths.bytes().enumerate() {
                let module = if i % 2 == 0 { '1' } else { '0' };
                out.extend(std::iter::repeat_n(module, usize::from(width - b'0')));
            }
        }
        out
    }

    #[test]
    fn code39_known_vector_and_checksum() {
        // Modulo-43 by hand: "CODE 39" values are
        // C=12, O=24, D=13, E=14, SP=38, 3=3, 9=9; sum = 113, 113 % 43 = 27,
        // and value 27 is 'R'. "CODE39" sums to 75, 75 % 43 = 32 = 'W'.
        assert_eq!(code39_check_char("CODE 39"), Ok('R'));
        assert_eq!(code39_check_char("CODE39"), Ok('W'));
        assert_eq!(code39_check_char("A"), Ok('A')); // 10 % 43 = 10.

        // '*', 'A' and '*' from the spec table, gaps included, quiet excluded.
        let modules = encode_code39("A", false).unwrap();
        assert_eq!(modules.len(), 2 * CODE39_QUIET_ZONE + 3 * 15 + 2);
        let rendered = bits(&modules);
        let symbol = &rendered[CODE39_QUIET_ZONE..rendered.len() - CODE39_QUIET_ZONE];
        assert_eq!(
            symbol,
            code39_expected(&["131131311", "311113113", "131131311"])
        );
        assert_quiet_zones(&modules, CODE39_QUIET_ZONE, CODE39_QUIET_ZONE);

        // With the checksum, "A" carries a second 'A' before the stop '*'.
        let checked = encode_code39("A", true).unwrap();
        assert_eq!(checked.len(), 2 * CODE39_QUIET_ZONE + 4 * 15 + 3);
        let rendered = bits(&checked);
        let symbol = &rendered[CODE39_QUIET_ZONE..rendered.len() - CODE39_QUIET_ZONE];
        assert_eq!(
            symbol,
            code39_expected(&["131131311", "311113113", "311113113", "131131311"])
        );
        assert_ne!(modules, checked);
    }

    #[test]
    fn code39_rejects_bad_charset_and_length() {
        assert_eq!(encode_code39("", false), Err(SymbologyError::EmptyInput));
        for (text, character, index) in [
            ("abc", 'a', 0), // No lowercase in Code 39.
            ("A*B", '*', 1), // '*' is reserved for start/stop.
            ("A_B", '_', 1),
            ("A\u{e9}", '\u{e9}', 1),
        ] {
            assert_eq!(
                encode_code39(text, false),
                Err(SymbologyError::InvalidCharacter { character, index }),
                "{text:?}"
            );
            assert!(code39_check_char(text).is_err(), "{text:?}");
        }
        assert_eq!(
            encode_code39(&"A".repeat(MAX_CODE39_TEXT_LEN + 1), true),
            Err(SymbologyError::TooLong {
                max: MAX_CODE39_TEXT_LEN,
                actual: MAX_CODE39_TEXT_LEN + 1,
            })
        );
        // The full data charset is accepted.
        let all: String = CODE39_CHARSET.iter().map(|&b| b as char).collect();
        assert!(encode_code39(&all, true).is_ok());
        // A tampered data character changes the check character.
        assert_ne!(code39_check_char("CODE 39"), code39_check_char("CODE 38"));
    }

    fn gs1_symbols_of(elements: &[Gs1Element]) -> Vec<usize> {
        gs1_symbols(&gs1_tokens(elements))
    }

    #[test]
    fn gs1_128_gtin_only_known_vector() {
        // GTIN-14 04006381333931 pads the verified EAN 4006381333931; the GS1
        // modulo-10 check digit is unchanged by a leading zero, so it is 1.
        let elements = [Gs1Element::gtin14("04006381333931").unwrap()];
        // Start C, FNC1, digit pairs of "01"+"04006381333931", check, stop.
        // Check: (105 + 102 + 2*1 + 3*4 + 4*0 + 5*63 + 6*81 + 7*33 + 8*39 +
        // 9*31) % 103 = 93.
        assert_eq!(
            gs1_symbols_of(&elements),
            [105, 102, 1, 4, 0, 63, 81, 33, 39, 31, 93, 106]
        );
        let modules = encode_gs1_128(&elements).unwrap();
        assert_eq!(modules.len(), 2 * GS1_128_QUIET_ZONE + 11 * 11 + 13);
        assert_quiet_zones(&modules, GS1_128_QUIET_ZONE, GS1_128_QUIET_ZONE);
    }

    #[test]
    fn gs1_128_set_switching_and_fnc1_separator_vectors() {
        // GTIN in Set C, then AI (10) "ABC123": the pair "10" stays in C,
        // "Code B" (100) switches for the letters, and the trailing digit run
        // of 3 is too short to switch back. Check digit of the sequence % 103
        // is 88. No trailing FNC1: (10) is the last element.
        let elements = [
            Gs1Element::gtin14("04006381333931").unwrap(),
            Gs1Element::batch("ABC123").unwrap(),
        ];
        assert_eq!(
            gs1_symbols_of(&elements),
            [
                105, 102, 1, 4, 0, 63, 81, 33, 39, 31, 10, 100, 33, 34, 35, 17, 18, 19, 88, 106
            ]
        );

        // (10) "AB" then (21) "XY": only 2 leading digits, so Start B. The
        // variable-length (10) is not last, so an FNC1 separator follows it.
        let elements = [
            Gs1Element::batch("AB").unwrap(),
            Gs1Element::serial("XY").unwrap(),
        ];
        assert_eq!(
            gs1_symbols_of(&elements),
            [104, 102, 17, 16, 33, 34, 102, 18, 17, 56, 57, 66, 106]
        );
        let modules = encode_gs1_128(&elements).unwrap();
        assert_quiet_zones(&modules, GS1_128_QUIET_ZONE, GS1_128_QUIET_ZONE);

        // A long digit batch uses Set C pairs after the AI: "10"+"123456".
        let elements = [Gs1Element::batch("123456").unwrap()];
        let symbols = gs1_symbols_of(&elements);
        assert_eq!(&symbols[..6], [105, 102, 10, 12, 34, 56]);
        assert_eq!(symbols.len(), 8);

        // Odd digit run met in Set B: one digit stays in B, then "Code C"
        // (99) pairs the rest. (10) "A12345": check % 103 = 75.
        let elements = [Gs1Element::batch("A12345").unwrap()];
        assert_eq!(
            gs1_symbols_of(&elements),
            [104, 102, 17, 16, 33, 17, 99, 23, 45, 75, 106]
        );

        // Single digit left in Set C before an FNC1 separator: (10) "123"
        // encodes pairs 10, 12, switches to B for '3', then the separator
        // and (21) "AB" follow in B. Check % 103 = 3.
        let elements = [
            Gs1Element::batch("123").unwrap(),
            Gs1Element::serial("AB").unwrap(),
        ];
        assert_eq!(
            gs1_symbols_of(&elements),
            [105, 102, 10, 12, 100, 19, 102, 18, 17, 33, 34, 3, 106]
        );

        // Accessors expose exactly what was validated, for human-readable
        // rendering such as "(01)04006381333931(21)AB".
        assert_eq!(elements[0].ai(), "10");
        assert_eq!(elements[0].value(), "123");
        assert_eq!(elements[1].ai(), "21");
        assert_eq!(Gs1Element::new("01", "04006381333931").unwrap().ai(), "01");
    }

    #[test]
    fn gs1_128_rejects_unsupported_ai_and_invalid_values() {
        for ai in ["17", "99", "3103", "", "1"] {
            assert_eq!(
                Gs1Element::new(ai, "1234"),
                Err(SymbologyError::UnsupportedAi { ai: ai.to_owned() }),
                "{ai:?}"
            );
        }
        // GTIN: wrong check digit, wrong length, non-digit.
        assert_eq!(
            Gs1Element::gtin14("04006381333932"),
            Err(SymbologyError::InvalidCheckDigit {
                expected: 1,
                actual: 2,
            })
        );
        assert_eq!(
            Gs1Element::gtin14("4006381333931"),
            Err(SymbologyError::InvalidLength {
                expected: 14,
                actual: 13,
            })
        );
        assert!(matches!(
            Gs1Element::gtin14("0400638133393A"),
            Err(SymbologyError::InvalidCharacter { .. })
        ));
        // Variable AIs: empty, over 20 chars, and non-alphanumeric input such
        // as '-' or lowercase-accented text never passes through unvalidated.
        // Lowercase ASCII letters are alphanumeric and are accepted.
        assert_eq!(Gs1Element::batch(""), Err(SymbologyError::EmptyInput));
        assert_eq!(
            Gs1Element::serial(&"S".repeat(MAX_GS1_VARIABLE_LEN + 1)),
            Err(SymbologyError::TooLong {
                max: MAX_GS1_VARIABLE_LEN,
                actual: MAX_GS1_VARIABLE_LEN + 1,
            })
        );
        for value in ["LOT-1", "LOT 1", "LOT_1", "caf\u{e9}"] {
            assert!(
                matches!(
                    Gs1Element::batch(value),
                    Err(SymbologyError::InvalidCharacter { .. })
                ),
                "{value:?}"
            );
        }
        assert!(Gs1Element::batch("Lot2026a").is_ok());
        assert!(Gs1Element::serial("SN0001").is_ok());
    }

    #[test]
    fn gs1_128_rejects_empty_duplicate_and_overlong_symbols() {
        assert_eq!(encode_gs1_128(&[]), Err(SymbologyError::EmptyInput));
        let duplicate = [
            Gs1Element::batch("LOT1").unwrap(),
            Gs1Element::batch("LOT2").unwrap(),
        ];
        assert_eq!(
            encode_gs1_128(&duplicate),
            Err(SymbologyError::DuplicateAi { ai: "10" })
        );
        // 16 (AI 01 + GTIN) + 22 + 1 separator + 22 = 61 data chars > 48.
        let overlong = [
            Gs1Element::gtin14("04006381333931").unwrap(),
            Gs1Element::batch(&"B".repeat(20)).unwrap(),
            Gs1Element::serial(&"S".repeat(20)).unwrap(),
        ];
        assert_eq!(
            encode_gs1_128(&overlong),
            Err(SymbologyError::TooLong {
                max: MAX_GS1_DATA_CHARS,
                actual: 61,
            })
        );
        // Exactly 48 data chars is accepted: 16 + 22 + 1 + 9 = 48.
        let at_limit = [
            Gs1Element::gtin14("04006381333931").unwrap(),
            Gs1Element::batch(&"B".repeat(20)).unwrap(),
            Gs1Element::serial(&"S".repeat(7)).unwrap(),
        ];
        assert!(encode_gs1_128(&at_limit).is_ok());
    }

    #[test]
    fn every_symbology_starts_and_ends_with_its_quiet_zone() {
        let code128 = encode_code128_b(&CodeText::parse("WebcamBarcode 123").unwrap());
        assert_quiet_zones(&code128, CODE128_QUIET_ZONE, CODE128_QUIET_ZONE);
        let ean = encode_ean13("590123412345").unwrap();
        assert_quiet_zones(&ean, EAN13_LEFT_QUIET_ZONE, EAN13_RIGHT_QUIET_ZONE);
        let code39 = encode_code39("CODE 39", true).unwrap();
        assert_quiet_zones(&code39, CODE39_QUIET_ZONE, CODE39_QUIET_ZONE);
        let gs1 = encode_gs1_128(&[
            Gs1Element::gtin14("04006381333931").unwrap(),
            Gs1Element::serial("SN0001").unwrap(),
        ])
        .unwrap();
        assert_quiet_zones(&gs1, GS1_128_QUIET_ZONE, GS1_128_QUIET_ZONE);
    }
}
