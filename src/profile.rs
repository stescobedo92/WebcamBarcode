//! Per-task validation profiles.
//!
//! A profile is a task-specific rule layer on top of [`crate::number::Digits`],
//! which already guarantees 1-48 ASCII digits as an exact string. Profiles
//! never parse the value into an integer, never trim or repair input, and
//! preserve leading zeros: length, prefix and check-digit rules all operate
//! on the raw digit bytes, anchored at the right (check digit) end.
//!
//! Line format (version 1, one profile per line, fields in this order):
//! `profile:v1|name=<name>|len=<digits or ->|prefix=<digits or ->|check=<kind>`
//! where `<kind>` is `none`, `mod10-luhn` or `ean-mod10`.

use std::fmt;

use crate::number::{Digits, MAX_DIGITS};

const MAX_NAME_CHARS: usize = 64;
const LINE_HEADER: &str = "profile:v1";

/// Check-digit algorithm a profile requires, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    None,
    /// Luhn mod-10: from the rightmost digit, double every second digit.
    Mod10Luhn,
    /// GS1 mod-10 (EAN/UPC): payload digits are weighted 3, 1, 3, 1...
    /// starting with weight 3 for the digit left of the check digit.
    EanMod10,
}

impl CheckKind {
    fn token(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Mod10Luhn => "mod10-luhn",
            Self::EanMod10 => "ean-mod10",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "none" => Some(Self::None),
            "mod10-luhn" => Some(Self::Mod10Luhn),
            "ean-mod10" => Some(Self::EanMod10),
            _ => None,
        }
    }
}

impl fmt::Display for CheckKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.token())
    }
}

/// Why a value was rejected by a profile, or why a profile cannot exist.
/// Each variant maps to a distinct, actionable message for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    WrongLength {
        expected: usize,
        got: usize,
    },
    WrongPrefix,
    BadCheckDigit,
    /// A check digit needs at least one payload digit before it.
    TooShortForCheck {
        got: usize,
    },
    /// The profile definition itself is impossible; see `reason`.
    InvalidProfile {
        reason: &'static str,
    },
    /// A serialized line is not exactly in the version 1 format.
    InvalidLine {
        reason: &'static str,
    },
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongLength { expected, got } => {
                write!(f, "expected exactly {expected} digits, got {got}")
            }
            Self::WrongPrefix => f.write_str("value does not start with the required prefix"),
            Self::BadCheckDigit => f.write_str("check digit does not match"),
            Self::TooShortForCheck { got } => {
                write!(f, "check digit requires at least 2 digits, got {got}")
            }
            Self::InvalidProfile { reason } => write!(f, "invalid profile: {reason}"),
            Self::InvalidLine { reason } => write!(f, "invalid profile line: {reason}"),
        }
    }
}

impl std::error::Error for ProfileError {}

fn invalid_profile(reason: &'static str) -> ProfileError {
    ProfileError::InvalidProfile { reason }
}

fn invalid_line(reason: &'static str) -> ProfileError {
    ProfileError::InvalidLine { reason }
}

/// Luhn mod-10 over raw ASCII digit bytes, anchored at the right end so
/// leading zeros never change which payload digits get doubled.
fn luhn_valid(bytes: &[u8]) -> bool {
    debug_assert!(bytes.iter().all(u8::is_ascii_digit));
    if bytes.len() < 2 {
        return false;
    }
    let mut sum: u32 = 0;
    for (from_right, byte) in bytes.iter().rev().enumerate() {
        let mut digit = u32::from(byte - b'0');
        if from_right % 2 == 1 {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
    }
    sum.is_multiple_of(10)
}

/// GS1 mod-10 over raw ASCII digit bytes. Anchoring the 3/1 weights at the
/// digit left of the check digit makes this correct for any length >= 2,
/// unlike weighting by position counted from the left.
fn ean_valid(bytes: &[u8]) -> bool {
    debug_assert!(bytes.iter().all(u8::is_ascii_digit));
    if bytes.len() < 2 {
        return false;
    }
    let (payload, check) = bytes.split_at(bytes.len() - 1);
    let mut sum: u32 = 0;
    for (from_right, byte) in payload.iter().rev().enumerate() {
        let weight = if from_right % 2 == 0 { 3 } else { 1 };
        sum += u32::from(byte - b'0') * weight;
    }
    (10 - sum % 10) % 10 == u32::from(check[0] - b'0')
}

fn check_valid(kind: CheckKind, bytes: &[u8]) -> bool {
    match kind {
        CheckKind::None => true,
        CheckKind::Mod10Luhn => luhn_valid(bytes),
        CheckKind::EanMod10 => ean_valid(bytes),
    }
}

/// Rejects every profile that no [`Digits`] value could ever satisfy.
fn validate_profile_fields(
    name: &str,
    exact_len: Option<usize>,
    required_prefix: Option<&str>,
    check: CheckKind,
) -> Result<(), ProfileError> {
    if name.is_empty() {
        return Err(invalid_profile("name must not be empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid_profile("name must be at most 64 characters"));
    }
    if name.chars().any(|c| c == '|' || c == '=' || c.is_control()) {
        return Err(invalid_profile(
            "name must not contain '|', '=' or control characters",
        ));
    }
    if name.starts_with(char::is_whitespace) || name.ends_with(char::is_whitespace) {
        return Err(invalid_profile(
            "name must not start or end with whitespace",
        ));
    }
    if let Some(len) = exact_len {
        if len == 0 {
            return Err(invalid_profile("exact_len must be at least 1"));
        }
        if len > MAX_DIGITS {
            return Err(invalid_profile("exact_len must be at most 48"));
        }
        if check != CheckKind::None && len < 2 {
            return Err(invalid_profile(
                "a check digit requires exact_len of at least 2",
            ));
        }
    }
    if let Some(prefix) = required_prefix {
        if prefix.is_empty() {
            return Err(invalid_profile(
                "required_prefix must not be empty; use None for no prefix",
            ));
        }
        if !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid_profile(
                "required_prefix must contain ASCII digits only",
            ));
        }
        if prefix.len() > MAX_DIGITS {
            return Err(invalid_profile("required_prefix must be at most 48 digits"));
        }
        if let Some(len) = exact_len {
            if prefix.len() > len {
                return Err(invalid_profile(
                    "required_prefix must not be longer than exact_len",
                ));
            }
            // A prefix as long as the value fixes every digit; if that one
            // candidate fails the required check digit, nothing can pass.
            if prefix.len() == len && !check_valid(check, prefix.as_bytes()) {
                return Err(invalid_profile(
                    "required_prefix fixes the whole value but fails its check digit",
                ));
            }
        }
    }
    Ok(())
}

/// A validated task rule: optional exact length, optional required prefix
/// and an optional check digit. Fields are private so every instance was
/// built by [`ValidationProfile::new`], a factory, or
/// [`ValidationProfile::from_line`]; use the getters to read them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationProfile {
    name: String,
    exact_len: Option<usize>,
    required_prefix: Option<String>,
    check: CheckKind,
}

impl ValidationProfile {
    /// Validated constructor. Rejects impossible profiles (see module docs
    /// and `validate_profile_fields`) instead of storing them.
    pub fn new(
        name: String,
        exact_len: Option<usize>,
        required_prefix: Option<String>,
        check: CheckKind,
    ) -> Result<Self, ProfileError> {
        validate_profile_fields(&name, exact_len, required_prefix.as_deref(), check)?;
        Ok(Self {
            name,
            exact_len,
            required_prefix,
            check,
        })
    }

    /// No extra rules: any [`Digits`] value of 1-48 digits passes.
    pub fn generic() -> Self {
        Self::new("generic".to_owned(), None, None, CheckKind::None)
            .expect("static generic profile is valid")
    }

    /// Exactly 13 digits with a GS1 mod-10 (EAN-13) check digit.
    pub fn ean13() -> Self {
        Self::new("ean13".to_owned(), Some(13), None, CheckKind::EanMod10)
            .expect("static ean13 profile is valid")
    }

    /// Exactly `len` digits, no prefix or check digit. The generated name
    /// is `fixed-<len>` so different lengths stay distinct in settings.
    pub fn fixed(len: usize) -> Result<Self, ProfileError> {
        Self::new(format!("fixed-{len}"), Some(len), None, CheckKind::None)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn exact_len(&self) -> Option<usize> {
        self.exact_len
    }

    pub fn required_prefix(&self) -> Option<&str> {
        self.required_prefix.as_deref()
    }

    pub fn check(&self) -> CheckKind {
        self.check
    }

    /// Checks a value against this profile in a fixed order so the UI gets
    /// one deterministic reason: profile sanity, length, prefix, check
    /// digit. The value is compared as an exact string, never repaired.
    pub fn validate(&self, digits: &Digits) -> Result<(), ProfileError> {
        validate_profile_fields(
            &self.name,
            self.exact_len,
            self.required_prefix.as_deref(),
            self.check,
        )?;
        let text = digits.as_str();
        let bytes = text.as_bytes();
        if let Some(expected) = self.exact_len
            && bytes.len() != expected
        {
            return Err(ProfileError::WrongLength {
                expected,
                got: bytes.len(),
            });
        }
        if let Some(prefix) = &self.required_prefix
            && !text.starts_with(prefix.as_str())
        {
            return Err(ProfileError::WrongPrefix);
        }
        match self.check {
            CheckKind::None => Ok(()),
            CheckKind::Mod10Luhn | CheckKind::EanMod10 if bytes.len() < 2 => {
                Err(ProfileError::TooShortForCheck { got: bytes.len() })
            }
            kind if check_valid(kind, bytes) => Ok(()),
            _ => Err(ProfileError::BadCheckDigit),
        }
    }
}

fn parse_len_field(value: &str) -> Result<Option<usize>, ProfileError> {
    if value == "-" {
        return Ok(None);
    }
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid_line("len must be '-' or ASCII digits"));
    }
    if value.len() > 1 && value.starts_with('0') {
        return Err(invalid_line("len must not have leading zeros"));
    }
    let mut parsed: usize = 0;
    for byte in value.bytes() {
        parsed = parsed
            .checked_mul(10)
            .and_then(|n| n.checked_add(usize::from(byte - b'0')))
            .ok_or_else(|| invalid_line("len is too large"))?;
    }
    Ok(Some(parsed))
}

fn field_value<'a>(field: &'a str, key: &str) -> Result<&'a str, ProfileError> {
    field
        .strip_prefix(key)
        .ok_or_else(|| invalid_line("unexpected field; expected name, len, prefix, check in order"))
}

impl ValidationProfile {
    /// Serializes to the version 1 line format described in the module
    /// docs. The line contains no newline; join lines in the caller.
    pub fn to_line(&self) -> String {
        let len = match self.exact_len {
            Some(len) => len.to_string(),
            None => "-".to_owned(),
        };
        let prefix = self.required_prefix.as_deref().unwrap_or("-");
        format!(
            "{LINE_HEADER}|name={}|len={len}|prefix={prefix}|check={}",
            self.name,
            self.check.token()
        )
    }

    /// Parses one version 1 line exactly. Fail-closed: no trimming, no
    /// field reordering, no unknown fields and no repairs. Syntactic
    /// problems return `InvalidLine`; a well-formed line naming an
    /// impossible profile returns `InvalidProfile` from the constructor.
    pub fn from_line(line: &str) -> Result<Self, ProfileError> {
        if line.is_empty() {
            return Err(invalid_line("line is empty"));
        }
        if line.chars().any(char::is_control) {
            return Err(invalid_line("line must not contain control characters"));
        }
        if line.starts_with(char::is_whitespace) || line.ends_with(char::is_whitespace) {
            return Err(invalid_line("line must not start or end with whitespace"));
        }
        let fields: Vec<&str> = line.split('|').collect();
        if fields.len() != 5 {
            return Err(invalid_line("line must have exactly 5 '|' fields"));
        }
        if fields[0] != LINE_HEADER {
            return Err(invalid_line("unsupported header; expected profile:v1"));
        }
        let name = field_value(fields[1], "name=")?.to_owned();
        let exact_len = parse_len_field(field_value(fields[2], "len=")?)?;
        let prefix_field = field_value(fields[3], "prefix=")?;
        let required_prefix = if prefix_field == "-" {
            None
        } else {
            Some(prefix_field.to_owned())
        };
        let check = CheckKind::from_token(field_value(fields[4], "check=")?)
            .ok_or_else(|| invalid_line("unknown check kind"))?;
        Self::new(name, exact_len, required_prefix, check)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digits(text: &str) -> Digits {
        Digits::parse(text).unwrap()
    }

    fn profile(
        exact_len: Option<usize>,
        required_prefix: Option<&str>,
        check: CheckKind,
    ) -> ValidationProfile {
        ValidationProfile::new(
            "test".to_owned(),
            exact_len,
            required_prefix.map(str::to_owned),
            check,
        )
        .unwrap()
    }

    #[test]
    fn generic_accepts_any_length_including_leading_zeros() {
        let generic = ValidationProfile::generic();
        assert_eq!(generic.name(), "generic");
        assert_eq!(generic.exact_len(), None);
        assert_eq!(generic.required_prefix(), None);
        assert_eq!(generic.check(), CheckKind::None);
        for text in ["0", "007", "00000"] {
            assert_eq!(generic.validate(&digits(text)), Ok(()), "{text}");
        }
        assert_eq!(generic.validate(&digits(&"9".repeat(MAX_DIGITS))), Ok(()));
    }

    #[test]
    fn fixed_enforces_exact_length_with_expected_and_got() {
        let fixed = ValidationProfile::fixed(4).unwrap();
        assert_eq!(fixed.name(), "fixed-4");
        assert_eq!(fixed.validate(&digits("0018")), Ok(()));
        assert_eq!(
            fixed.validate(&digits("018")),
            Err(ProfileError::WrongLength {
                expected: 4,
                got: 3
            })
        );
        assert_eq!(
            fixed.validate(&digits("00018")),
            Err(ProfileError::WrongLength {
                expected: 4,
                got: 5
            })
        );
    }

    #[test]
    fn prefix_must_match_exactly_including_leading_zeros() {
        let prefixed = profile(Some(6), Some("007"), CheckKind::None);
        assert_eq!(prefixed.validate(&digits("007123")), Ok(()));
        assert_eq!(
            prefixed.validate(&digits("070123")),
            Err(ProfileError::WrongPrefix)
        );
        // Length is reported before prefix (fixed validation order).
        assert_eq!(
            prefixed.validate(&digits("00712")),
            Err(ProfileError::WrongLength {
                expected: 6,
                got: 5
            })
        );
        // Without an exact length, a value shorter than the prefix cannot
        // start with it and fails as WrongPrefix, never by padding.
        let open = profile(None, Some("007"), CheckKind::None);
        assert_eq!(open.validate(&digits("00")), Err(ProfileError::WrongPrefix));
        assert_eq!(open.validate(&digits("007")), Ok(()));
    }

    #[test]
    fn luhn_vectors_from_formula() {
        let luhn = profile(None, None, CheckKind::Mod10Luhn);
        // 79927398713 is the canonical Luhn example (check digit 3);
        // 4242424242424242 is the standard valid test number.
        // From the formula with leading zeros: payload 001 doubles the 1
        // (second from right) to 2, so the check digit must be 8. Extra
        // leading zeros add 0 and cannot change parity from the right.
        for text in ["79927398713", "4242424242424242", "0018", "0079927398713"] {
            assert_eq!(luhn.validate(&digits(text)), Ok(()), "{text}");
        }
        for text in ["79927398710", "4242424242424241", "0019"] {
            assert_eq!(
                luhn.validate(&digits(text)),
                Err(ProfileError::BadCheckDigit),
                "{text}"
            );
        }
    }

    #[test]
    fn ean_vectors_from_formula() {
        let ean = profile(None, None, CheckKind::EanMod10);
        // 5901234123457 and 4006381333931 are published EAN-13 examples;
        // 96385074 is the published EAN-8 example. From the formula with
        // leading zeros: payload 001 gives 1*3 = 3, so the check digit is 7.
        for text in ["5901234123457", "4006381333931", "96385074", "0017", "17"] {
            assert_eq!(ean.validate(&digits(text)), Ok(()), "{text}");
        }
        for text in ["5901234123458", "96385075", "0018", "18"] {
            assert_eq!(
                ean.validate(&digits(text)),
                Err(ProfileError::BadCheckDigit),
                "{text}"
            );
        }
    }

    #[test]
    fn ean13_profile_combines_length_and_check() {
        let ean13 = ValidationProfile::ean13();
        assert_eq!(ean13.name(), "ean13");
        assert_eq!(ean13.exact_len(), Some(13));
        assert_eq!(ean13.check(), CheckKind::EanMod10);
        assert_eq!(ean13.validate(&digits("5901234123457")), Ok(()));
        // Leading zeros: payload 000000000001 sums to 1*3 = 3, check is 7.
        assert_eq!(ean13.validate(&digits("0000000000017")), Ok(()));
        assert_eq!(
            ean13.validate(&digits("5901234123458")),
            Err(ProfileError::BadCheckDigit)
        );
        // Length is reported before the check digit (fixed order).
        assert_eq!(
            ean13.validate(&digits("96385074")),
            Err(ProfileError::WrongLength {
                expected: 13,
                got: 8
            })
        );
    }

    #[test]
    fn max_length_48_digit_checks_are_string_based() {
        // 47 ones: Luhn payload contributes 24*2 + 23*1 = 71, so the check
        // digit is 9. EAN payload contributes 24*3 + 23*1 = 95, so the
        // check digit is 5. Both values exceed any native integer type.
        let luhn48 = profile(Some(MAX_DIGITS), None, CheckKind::Mod10Luhn);
        let ean48 = profile(Some(MAX_DIGITS), None, CheckKind::EanMod10);
        assert_eq!(
            luhn48.validate(&digits(&format!("{}9", "1".repeat(47)))),
            Ok(())
        );
        assert_eq!(
            ean48.validate(&digits(&format!("{}5", "1".repeat(47)))),
            Ok(())
        );
        assert_eq!(
            luhn48.validate(&digits(&format!("{}5", "1".repeat(47)))),
            Err(ProfileError::BadCheckDigit)
        );
        // All zeros sums to 0, so it satisfies both formulas as specified.
        assert_eq!(luhn48.validate(&digits(&"0".repeat(MAX_DIGITS))), Ok(()));
        assert_eq!(ean48.validate(&digits(&"0".repeat(MAX_DIGITS))), Ok(()));
    }

    #[test]
    fn check_requires_at_least_two_digits_at_validate_time() {
        for kind in [CheckKind::Mod10Luhn, CheckKind::EanMod10] {
            let checked = profile(None, None, kind);
            assert_eq!(
                checked.validate(&digits("0")),
                Err(ProfileError::TooShortForCheck { got: 1 }),
                "{kind}"
            );
        }
        // Prefix is reported before the check digit (fixed order).
        let both = profile(None, Some("9"), CheckKind::Mod10Luhn);
        assert_eq!(
            both.validate(&digits("0019")),
            Err(ProfileError::WrongPrefix)
        );
    }

    #[test]
    fn constructor_rejects_impossible_profiles() {
        let cases: Vec<Result<ValidationProfile, ProfileError>> = vec![
            ValidationProfile::new(String::new(), None, None, CheckKind::None),
            ValidationProfile::new(" x".to_owned(), None, None, CheckKind::None),
            ValidationProfile::new("x ".to_owned(), None, None, CheckKind::None),
            ValidationProfile::new("a|b".to_owned(), None, None, CheckKind::None),
            ValidationProfile::new("a=b".to_owned(), None, None, CheckKind::None),
            ValidationProfile::new("a\nb".to_owned(), None, None, CheckKind::None),
            ValidationProfile::new("a".repeat(65), None, None, CheckKind::None),
            ValidationProfile::fixed(0),
            ValidationProfile::fixed(MAX_DIGITS + 1),
            ValidationProfile::new("x".to_owned(), Some(0), None, CheckKind::None),
            ValidationProfile::new("x".to_owned(), Some(49), None, CheckKind::None),
            ValidationProfile::new("x".to_owned(), Some(1), None, CheckKind::EanMod10),
            ValidationProfile::new("x".to_owned(), Some(1), None, CheckKind::Mod10Luhn),
            ValidationProfile::new("x".to_owned(), None, Some(String::new()), CheckKind::None),
            ValidationProfile::new(
                "x".to_owned(),
                None,
                Some("12a".to_owned()),
                CheckKind::None,
            ),
            ValidationProfile::new(
                "x".to_owned(),
                None,
                Some(" 12".to_owned()),
                CheckKind::None,
            ),
            ValidationProfile::new(
                "x".to_owned(),
                None,
                Some("+12".to_owned()),
                CheckKind::None,
            ),
            ValidationProfile::new(
                "x".to_owned(),
                None,
                Some("１２".to_owned()),
                CheckKind::None,
            ),
            ValidationProfile::new(
                "x".to_owned(),
                None,
                Some("0".repeat(MAX_DIGITS + 1)),
                CheckKind::None,
            ),
            ValidationProfile::new(
                "x".to_owned(),
                Some(3),
                Some("0007".to_owned()),
                CheckKind::None,
            ),
            // Prefix fixes all 4 digits; 0019 fails Luhn (0018 would pass).
            ValidationProfile::new(
                "x".to_owned(),
                Some(4),
                Some("0019".to_owned()),
                CheckKind::Mod10Luhn,
            ),
        ];
        for (index, result) in cases.into_iter().enumerate() {
            assert!(
                matches!(result, Err(ProfileError::InvalidProfile { .. })),
                "case {index}: {result:?}"
            );
        }
    }

    #[test]
    fn constructor_accepts_boundary_profiles() {
        assert!(ValidationProfile::fixed(1).is_ok());
        assert!(ValidationProfile::fixed(MAX_DIGITS).is_ok());
        assert!(ValidationProfile::new("a".repeat(64), None, None, CheckKind::None).is_ok());
        // Shortest possible checked profiles.
        assert!(ValidationProfile::new("x".to_owned(), Some(2), None, CheckKind::EanMod10).is_ok());
        assert!(
            ValidationProfile::new("x".to_owned(), Some(2), None, CheckKind::Mod10Luhn).is_ok()
        );
        // A prefix may cover the whole value when no check digit exists...
        let whole = profile(Some(3), Some("007"), CheckKind::None);
        assert_eq!(whole.validate(&digits("007")), Ok(()));
        // ...or when that one fixed candidate passes the check digit.
        let whole_checked = profile(Some(4), Some("0018"), CheckKind::Mod10Luhn);
        assert_eq!(whole_checked.validate(&digits("0018")), Ok(()));
    }

    #[test]
    fn line_round_trip_and_golden_format() {
        assert_eq!(
            ValidationProfile::generic().to_line(),
            "profile:v1|name=generic|len=-|prefix=-|check=none"
        );
        assert_eq!(
            ValidationProfile::ean13().to_line(),
            "profile:v1|name=ean13|len=13|prefix=-|check=ean-mod10"
        );
        assert_eq!(
            ValidationProfile::fixed(8).unwrap().to_line(),
            "profile:v1|name=fixed-8|len=8|prefix=-|check=none"
        );
        let custom = ValidationProfile::new(
            "store card".to_owned(),
            Some(10),
            Some("007".to_owned()),
            CheckKind::Mod10Luhn,
        )
        .unwrap();
        assert_eq!(
            custom.to_line(),
            "profile:v1|name=store card|len=10|prefix=007|check=mod10-luhn"
        );
        for original in [
            ValidationProfile::generic(),
            ValidationProfile::ean13(),
            ValidationProfile::fixed(1).unwrap(),
            ValidationProfile::fixed(MAX_DIGITS).unwrap(),
            custom,
        ] {
            let restored = ValidationProfile::from_line(&original.to_line()).unwrap();
            assert_eq!(restored, original);
            assert_eq!(restored.to_line(), original.to_line());
        }
        // A parsed prefix keeps its leading zeros exactly.
        let parsed =
            ValidationProfile::from_line("profile:v1|name=x|len=6|prefix=007|check=none").unwrap();
        assert_eq!(parsed.required_prefix(), Some("007"));
        assert_eq!(parsed.validate(&digits("007123")), Ok(()));
    }

    #[test]
    fn from_line_fails_closed_on_garbage() {
        // Syntactic garbage is InvalidLine and is never repaired.
        for line in [
            "",
            " ",
            " profile:v1|name=x|len=-|prefix=-|check=none",
            "profile:v1|name=x|len=-|prefix=-|check=none ",
            "profile:v1|name=x|len=-|prefix=-|check=none\n",
            "profile:v1|name=x\t|len=-|prefix=-|check=none",
            "profile:v2|name=x|len=-|prefix=-|check=none",
            "name=x|len=-|prefix=-|check=none",
            "profile:v1|name=x|len=-|prefix=-",
            "profile:v1|name=x|len=-|prefix=-|check=none|extra=1",
            "profile:v1|len=-|name=x|prefix=-|check=none",
            "profile:v1|name=x|prefix=-|len=-|check=none",
            "profile:v1|namex|len=-|prefix=-|check=none",
            "profile:v1|name=x|len=|prefix=-|check=none",
            "profile:v1|name=x|len=abc|prefix=-|check=none",
            "profile:v1|name=x|len=-1|prefix=-|check=none",
            "profile:v1|name=x|len=+1|prefix=-|check=none",
            "profile:v1|name=x|len=013|prefix=-|check=none",
            "profile:v1|name=x|len=99999999999999999999999999|prefix=-|check=none",
            "profile:v1|name=x|len=-|prefix=-|check=",
            "profile:v1|name=x|len=-|prefix=-|check=luhn",
            "profile:v1|name=x|len=-|prefix=-|check=NONE",
            "profile:v1|name=a|b|len=-|prefix=-|check=none",
        ] {
            assert!(
                matches!(
                    ValidationProfile::from_line(line),
                    Err(ProfileError::InvalidLine { .. })
                ),
                "{line:?}"
            );
        }
        // Well-formed lines naming impossible profiles are InvalidProfile.
        for line in [
            "profile:v1|name=|len=-|prefix=-|check=none",
            "profile:v1|name=x|len=0|prefix=-|check=none",
            "profile:v1|name=x|len=49|prefix=-|check=none",
            "profile:v1|name=x|len=1|prefix=-|check=ean-mod10",
            "profile:v1|name=x|len=-|prefix=|check=none",
            "profile:v1|name=x|len=-|prefix=12a|check=none",
            "profile:v1|name=x|len=3|prefix=0007|check=none",
            "profile:v1|name=a=b|len=-|prefix=-|check=none",
        ] {
            assert!(
                matches!(
                    ValidationProfile::from_line(line),
                    Err(ProfileError::InvalidProfile { .. })
                ),
                "{line:?}"
            );
        }
    }

    #[test]
    fn errors_display_actionable_messages() {
        assert_eq!(
            ProfileError::WrongLength {
                expected: 13,
                got: 8
            }
            .to_string(),
            "expected exactly 13 digits, got 8"
        );
        assert_eq!(
            ProfileError::BadCheckDigit.to_string(),
            "check digit does not match"
        );
        assert_eq!(CheckKind::EanMod10.to_string(), "ean-mod10");
    }
}
