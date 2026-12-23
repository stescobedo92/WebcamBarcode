//! Persistent user settings: one small `key=value` text file.
//!
//! File format, version 1. The first line is the header `settings:v1`;
//! every following line is exactly `key=value` with a lowercase
//! `snake_case` ASCII key. Only the first `=` separates key from value,
//! so values may themselves contain `=` (the `profile` value does).
//! Values never contain newlines or other control characters. Example:
//!
//! ```text
//! settings:v1
//! language=es
//! camera_index=1
//! profile=profile:v1|name=ean13|len=13|prefix=-|check=ean-mod10
//! auto_continuous=false
//! auto_copy=true
//! wedge_enter=false
//! symbology=ean13
//! dispatch_csv=C:\Users\alex\Documents\scans.csv
//! dispatch_url=http://127.0.0.1:8080/scans
//! export_dir=C:\Users\alex\Documents\labels
//! ```
//!
//! Parse policies ([`Settings::parse`] is fail-closed; nothing is trimmed,
//! repaired or guessed):
//!
//! - The header line must be exactly `settings:v1`. Anything else,
//!   including an empty file, is [`SettingsError::UnsupportedVersion`].
//!   A single leading UTF-8 BOM and CRLF line endings are accepted on
//!   read (common after hand-editing on Windows); [`Settings::serialize`]
//!   always writes LF only and no BOM.
//! - Unknown keys are ignored, including duplicates of them, so files
//!   written by a newer version stay readable. A line that is not
//!   `key=value`, a blank line, a key outside lowercase `snake_case`,
//!   a control character anywhere, or an overlong line is
//!   [`SettingsError::MalformedLine`]. Comments are not supported.
//! - A known key appearing twice is [`SettingsError::DuplicateKey`]; a
//!   known key with an invalid value is [`SettingsError::InvalidValue`]
//!   naming the key. Parsing stops at the first error.
//! - Every key is optional: a missing key keeps its [`Settings::default`]
//!   value. For the `Option` fields, `None` is encoded by omitting the
//!   key; an explicitly empty value (`dispatch_csv=`) is an error.
//! - `dispatch_url` must start with `http://`. `https://` is rejected at
//!   this layer on purpose: the whole application is `std`-only, so there
//!   is no TLS stack and an HTTPS endpoint could never be reached.
//!   Failing while saving beats failing at dispatch time.
//! - `profile` stores one `profile:v1|...` line exactly as produced by
//!   `crate::profile::ValidationProfile::to_line`. This module treats it
//!   as opaque text and validates only length and charset (non-empty, no
//!   control characters, no leading/trailing whitespace). Callers must
//!   still run it through `ValidationProfile::from_line` after loading
//!   and decide how to handle a profile error (for example, fall back to
//!   `ValidationProfile::generic`). `None` means "generic": no profile
//!   line is stored and no extra validation rules apply.
//!
//! [`Settings::default`] preserves the application's original behaviour:
//! English UI, camera 0, generic profile, Code 128 numeric, and every
//! automatic action or dispatch target switched off.
//!
//! Integration notes: load once at startup with [`Settings::load_from`]
//! (or [`default_path`]) before the first UI frame. The file is a few
//! hundred bytes, so the synchronous read cannot stall the UI; treat any
//! error as "run with defaults and tell the user why". Save only when the
//! user explicitly applies a settings change, never per frame or per
//! keystroke: [`Settings::save_to`] validates first, then writes a
//! sibling temporary file and renames it over the target, so a crash
//! mid-save cannot leave a half-written settings file.

use std::ffi::OsString;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const HEADER: &str = "settings:v1";

/// File name used by [`default_path`] and [`path_from`].
pub const FILE_NAME: &str = "settings.txt";

/// Application directory under the OS config base.
#[cfg(any(windows, target_os = "macos"))]
const APP_DIR_NAME: &str = "WebcamBarcode";
/// Application directory under the OS config base.
#[cfg(not(any(windows, target_os = "macos")))]
const APP_DIR_NAME: &str = "webcam-barcode";

const MAX_LINE_BYTES: usize = 8192;
const MAX_PROFILE_BYTES: usize = 512;
const MAX_URL_BYTES: usize = 2048;
const MAX_PATH_BYTES: usize = 4096;

/// UI language. The file tokens are the ISO 639-1 codes `en` and `es`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    En,
    Es,
}

impl Language {
    /// File token for this language (`en` or `es`).
    pub fn token(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    /// Parses a file token; anything but `en` or `es` returns `None`.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            _ => None,
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.token())
    }
}

/// Which barcode symbology the UI generates by default. This is only the
/// persisted choice; the encoders live in `crate::barcode` (numeric
/// Code 128) and `crate::symbology` (the rest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SymbologyChoice {
    /// The original behaviour: numeric input as Code 128 (Set C pairs).
    #[default]
    Code128Numeric,
    /// Code 128 Set B (printable ASCII text).
    Code128B,
    /// EAN-13.
    Ean13,
    /// Code 39.
    Code39,
    /// GS1-128 carrying a GTIN-14 (AI 01).
    Gs1Gtin14,
}

impl SymbologyChoice {
    /// File token for this choice.
    pub fn token(self) -> &'static str {
        match self {
            Self::Code128Numeric => "code128-numeric",
            Self::Code128B => "code128-b",
            Self::Ean13 => "ean13",
            Self::Code39 => "code39",
            Self::Gs1Gtin14 => "gs1-gtin14",
        }
    }

    /// Parses a file token; unknown tokens return `None`.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "code128-numeric" => Some(Self::Code128Numeric),
            "code128-b" => Some(Self::Code128B),
            "ean13" => Some(Self::Ean13),
            "code39" => Some(Self::Code39),
            "gs1-gtin14" => Some(Self::Gs1Gtin14),
            _ => None,
        }
    }
}

impl fmt::Display for SymbologyChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.token())
    }
}

/// Typed failure for parsing, validating, loading or saving settings.
#[derive(Debug)]
pub enum SettingsError {
    /// The first line is not exactly `settings:v1` (an empty file stores
    /// an empty `found`). `found` is truncated to keep errors small.
    UnsupportedVersion { found: String },
    /// A line breaks the file framing. `line` is 1-based; line 1 is the
    /// header.
    MalformedLine { line: usize, reason: &'static str },
    /// A known key appeared more than once.
    DuplicateKey { key: &'static str },
    /// A known key holds a value outside its allowed shape.
    InvalidValue {
        key: &'static str,
        reason: &'static str,
    },
    /// Underlying filesystem failure from `load_from` or `save_to`.
    Io(std::io::Error),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion { found } => {
                write!(
                    f,
                    "unsupported settings header {found:?}; expected \"{HEADER}\""
                )
            }
            Self::MalformedLine { line, reason } => {
                write!(f, "malformed settings at line {line}: {reason}")
            }
            Self::DuplicateKey { key } => write!(f, "duplicate settings key: {key}"),
            Self::InvalidValue { key, reason } => {
                write!(f, "invalid value for settings key {key}: {reason}")
            }
            Self::Io(error) => write!(f, "could not access settings file: {error}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for SettingsError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid(key: &'static str, reason: &'static str) -> SettingsError {
    SettingsError::InvalidValue { key, reason }
}

fn bool_from_token(token: &str) -> Option<bool> {
    match token {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn bool_token(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Camera index in canonical decimal form: ASCII digits, no sign, no
/// leading zeros (except `0` itself), fitting in a `u8`.
fn check_camera_index(value: &str) -> Result<u8, &'static str> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("expected a decimal integer between 0 and 255");
    }
    if value.len() > 1 && value.starts_with('0') {
        return Err("leading zeros are not allowed");
    }
    let mut parsed: u8 = 0;
    for byte in value.bytes() {
        parsed = parsed
            .checked_mul(10)
            .and_then(|n| n.checked_add(byte - b'0'))
            .ok_or("expected a decimal integer between 0 and 255")?;
    }
    Ok(parsed)
}

/// Charset and length gate for the opaque profile line. The field
/// semantics are `ValidationProfile::from_line`'s job, not this module's;
/// the checks here only guarantee the value can live on one settings
/// line and is not already unparseable for framing reasons. The 512-byte
/// cap covers the longest possible v1 line (64-char name, 48-digit
/// prefix) with room to spare.
fn check_profile_line(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("profile line must not be empty; omit the key for generic");
    }
    if value.len() > MAX_PROFILE_BYTES {
        return Err("profile line exceeds the maximum length");
    }
    if value.chars().any(char::is_control) {
        return Err("profile line must not contain control characters");
    }
    if value.starts_with(char::is_whitespace) || value.ends_with(char::is_whitespace) {
        return Err("profile line must not start or end with whitespace");
    }
    Ok(())
}

/// Shape gate for `dispatch_url`: `http://` only (there is no TLS in a
/// `std`-only build), a non-empty authority, no whitespace. This checks
/// shape only; reachability is the dispatch layer's problem.
fn check_dispatch_url(value: &str) -> Result<(), &'static str> {
    if value.len() > MAX_URL_BYTES {
        return Err("URL exceeds the maximum length");
    }
    if value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL must not contain whitespace or control characters");
    }
    let Some(rest) = value.strip_prefix("http://") else {
        return Err("only http:// URLs are supported (no TLS available)");
    };
    let authority = match rest.find(['/', '?', '#']) {
        Some(end) => &rest[..end],
        None => rest,
    };
    if authority.is_empty() {
        return Err("URL must include a host");
    }
    Ok(())
}

/// Shape gate for path values: non-empty, bounded, no control
/// characters. Existence is not checked: a dispatch CSV or export
/// directory may legitimately be created later.
fn check_path_value(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("path must not be empty; omit the key to disable it");
    }
    if value.len() > MAX_PATH_BYTES {
        return Err("path exceeds the maximum length");
    }
    if value.chars().any(char::is_control) {
        return Err("path must not contain control characters");
    }
    Ok(())
}

fn check_path_field(key: &'static str, path: &Path) -> Result<(), SettingsError> {
    let value = path
        .to_str()
        .ok_or_else(|| invalid(key, "path is not valid UTF-8"))?;
    check_path_value(value).map_err(|reason| invalid(key, reason))
}

/// All persisted user settings. Fields are public so the UI can bind to
/// them directly; [`Settings::validate`] (called by
/// [`Settings::save_to`]) is the gate that keeps unpersistable values
/// off disk. See the module docs for the file format and policies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// UI language. Default: English.
    pub language: Language,
    /// Camera device index. Default: 0.
    pub camera_index: u8,
    /// One `profile:v1|...` line as produced by
    /// `crate::profile::ValidationProfile::to_line`, stored opaquely.
    /// `None` (the default) means the generic profile.
    pub profile: Option<String>,
    /// Resume continuous capture automatically. Default: off.
    pub auto_continuous: bool,
    /// Copy each confirmed value to the clipboard. Default: off.
    pub auto_copy: bool,
    /// Send an Enter keystroke after wedge output. Default: off.
    pub wedge_enter: bool,
    /// Symbology generated by default. Default: numeric Code 128.
    pub symbology: SymbologyChoice,
    /// Append each dispatched value to this CSV file. Default: disabled.
    pub dispatch_csv: Option<PathBuf>,
    /// POST each dispatched value to this `http://` URL. Default: disabled.
    pub dispatch_url: Option<String>,
    /// Preferred directory for label exports. Default: unset (the export
    /// layer picks its own starting directory).
    pub export_dir: Option<PathBuf>,
}

impl Settings {
    /// Checks the fields the type system cannot constrain (profile line,
    /// dispatch URL, paths) against the same rules [`Settings::parse`]
    /// enforces, so anything that passes here round-trips through the
    /// file. [`Settings::save_to`] calls this before writing.
    pub fn validate(&self) -> Result<(), SettingsError> {
        if let Some(profile) = &self.profile {
            check_profile_line(profile).map_err(|reason| invalid("profile", reason))?;
        }
        if let Some(path) = &self.dispatch_csv {
            check_path_field("dispatch_csv", path)?;
        }
        if let Some(url) = &self.dispatch_url {
            check_dispatch_url(url).map_err(|reason| invalid("dispatch_url", reason))?;
        }
        if let Some(path) = &self.export_dir {
            check_path_field("export_dir", path)?;
        }
        Ok(())
    }

    /// Formats these settings in the version 1 file format: header, then
    /// every non-optional key in a fixed order, with optional keys present
    /// only when `Some`. The output is deterministic and ends with a
    /// newline.
    ///
    /// This is pure formatting and does not validate; it assumes
    /// [`Settings::validate`] passed ([`Settings::save_to`] enforces
    /// that). A non-UTF-8 path is written as an empty value, which
    /// [`Settings::parse`] then rejects — it never silently becomes a
    /// different path.
    pub fn serialize(&self) -> String {
        debug_assert!(
            self.validate().is_ok(),
            "serialize assumes validated settings; use save_to for the checked path"
        );
        fn push_kv(out: &mut String, key: &str, value: &str) {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        }

        let mut out = String::with_capacity(256);
        out.push_str(HEADER);
        out.push('\n');
        push_kv(&mut out, "language", self.language.token());
        push_kv(&mut out, "camera_index", &self.camera_index.to_string());
        if let Some(profile) = &self.profile {
            push_kv(&mut out, "profile", profile);
        }
        push_kv(
            &mut out,
            "auto_continuous",
            bool_token(self.auto_continuous),
        );
        push_kv(&mut out, "auto_copy", bool_token(self.auto_copy));
        push_kv(&mut out, "wedge_enter", bool_token(self.wedge_enter));
        push_kv(&mut out, "symbology", self.symbology.token());
        if let Some(path) = &self.dispatch_csv {
            push_kv(&mut out, "dispatch_csv", path.to_str().unwrap_or_default());
        }
        if let Some(url) = &self.dispatch_url {
            push_kv(&mut out, "dispatch_url", url);
        }
        if let Some(path) = &self.export_dir {
            push_kv(&mut out, "export_dir", path.to_str().unwrap_or_default());
        }
        out
    }
}

/// Marks a known key as seen, rejecting its second appearance.
fn claim(seen: &mut Vec<&'static str>, key: &'static str) -> Result<(), SettingsError> {
    if seen.contains(&key) {
        return Err(SettingsError::DuplicateKey { key });
    }
    seen.push(key);
    Ok(())
}

impl Settings {
    /// Parses the version 1 file format described in the module docs.
    /// Fail-closed: the first framing problem, duplicate known key or
    /// invalid known value aborts the parse; nothing is trimmed or
    /// repaired. Unknown keys are ignored for forward compatibility,
    /// missing keys keep their defaults.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default();
        if header != HEADER {
            return Err(SettingsError::UnsupportedVersion {
                found: header.chars().take(128).collect(),
            });
        }

        let mut settings = Self::default();
        let mut seen: Vec<&'static str> = Vec::new();
        for (index, line) in lines.enumerate() {
            let line_number = index + 2; // Line 1 is the header.
            let malformed = |reason| SettingsError::MalformedLine {
                line: line_number,
                reason,
            };
            if line.len() > MAX_LINE_BYTES {
                return Err(malformed("line exceeds the maximum length"));
            }
            if line.chars().any(char::is_control) {
                return Err(malformed("line contains a control character"));
            }
            if line.is_empty() {
                return Err(malformed("blank line"));
            }
            let Some(eq) = line.find('=') else {
                return Err(malformed("expected key=value"));
            };
            let (key, value) = (&line[..eq], &line[eq + 1..]);
            let key_ok = !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !key_ok {
                return Err(malformed("key must be lowercase snake_case"));
            }

            match key {
                "language" => {
                    claim(&mut seen, "language")?;
                    settings.language = Language::from_token(value)
                        .ok_or_else(|| invalid("language", "expected \"en\" or \"es\""))?;
                }
                "camera_index" => {
                    claim(&mut seen, "camera_index")?;
                    settings.camera_index = check_camera_index(value)
                        .map_err(|reason| invalid("camera_index", reason))?;
                }
                "profile" => {
                    claim(&mut seen, "profile")?;
                    check_profile_line(value).map_err(|r| invalid("profile", r))?;
                    settings.profile = Some(value.to_owned());
                }
                "auto_continuous" => {
                    claim(&mut seen, "auto_continuous")?;
                    settings.auto_continuous = bool_from_token(value).ok_or_else(|| {
                        invalid("auto_continuous", "expected \"true\" or \"false\"")
                    })?;
                }
                "auto_copy" => {
                    claim(&mut seen, "auto_copy")?;
                    settings.auto_copy = bool_from_token(value)
                        .ok_or_else(|| invalid("auto_copy", "expected \"true\" or \"false\""))?;
                }
                "wedge_enter" => {
                    claim(&mut seen, "wedge_enter")?;
                    settings.wedge_enter = bool_from_token(value)
                        .ok_or_else(|| invalid("wedge_enter", "expected \"true\" or \"false\""))?;
                }
                "symbology" => {
                    claim(&mut seen, "symbology")?;
                    settings.symbology = SymbologyChoice::from_token(value).ok_or_else(|| {
                        invalid(
                            "symbology",
                            "expected \"code128-numeric\", \"code128-b\", \"ean13\", \
                             \"code39\" or \"gs1-gtin14\"",
                        )
                    })?;
                }
                "dispatch_csv" => {
                    claim(&mut seen, "dispatch_csv")?;
                    check_path_value(value).map_err(|r| invalid("dispatch_csv", r))?;
                    settings.dispatch_csv = Some(PathBuf::from(value));
                }
                "dispatch_url" => {
                    claim(&mut seen, "dispatch_url")?;
                    check_dispatch_url(value).map_err(|r| invalid("dispatch_url", r))?;
                    settings.dispatch_url = Some(value.to_owned());
                }
                "export_dir" => {
                    claim(&mut seen, "export_dir")?;
                    check_path_value(value).map_err(|r| invalid("export_dir", r))?;
                    settings.export_dir = Some(PathBuf::from(value));
                }
                _ => {} // Future key from a newer version: ignore the line.
            }
        }
        Ok(settings)
    }

    /// Loads settings from `path`. A missing file is not an error: it
    /// returns [`Settings::default`] so first runs need no seeding. Any
    /// other I/O failure (including non-UTF-8 content) is
    /// [`SettingsError::Io`]; content problems are the typed parse
    /// errors from [`Settings::parse`].
    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Validates, then saves to `path`: creates the parent directory if
    /// needed, writes a sibling temporary file, flushes it to disk and
    /// renames it over `path`. The rename makes the visible update
    /// atomic on the same filesystem, so readers never see a partial
    /// file. On failure the temporary file is removed and the previous
    /// settings file, if any, is left untouched.
    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        self.validate()?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp_name = path.as_os_str().to_owned();
        tmp_name.push(format!(".tmp{}", std::process::id()));
        let tmp_path = PathBuf::from(tmp_name);

        let write_and_rename = || -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(self.serialize().as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp_path, path)
        };
        if let Err(error) = write_and_rename() {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error.into());
        }
        Ok(())
    }
}

/// Joins an OS config base directory to the settings file location:
/// `<base>/<app dir>/settings.txt`. Split out from [`default_path`] so
/// the joining logic is testable with an injected base on any OS.
pub fn path_from(config_base: &Path) -> PathBuf {
    config_base.join(APP_DIR_NAME).join(FILE_NAME)
}

/// The per-user settings file for this OS, resolved from environment
/// variables only (`std` has no config-directory API):
///
/// - Windows: `%APPDATA%\WebcamBarcode\settings.txt`
/// - Linux and other Unix: `$XDG_CONFIG_HOME/webcam-barcode/settings.txt`,
///   falling back to `$HOME/.config/webcam-barcode/settings.txt`
/// - macOS: `$HOME/Library/Application Support/WebcamBarcode/settings.txt`
///
/// Returns `None` when the needed variable is missing, empty or not an
/// absolute path; the caller then runs with defaults and should say so.
pub fn default_path() -> Option<PathBuf> {
    config_base().map(|base| path_from(&base))
}

#[cfg(windows)]
fn config_base() -> Option<PathBuf> {
    windows_config_base(std::env::var_os("APPDATA"))
}

#[cfg(target_os = "macos")]
fn config_base() -> Option<PathBuf> {
    macos_config_base(std::env::var_os("HOME"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn config_base() -> Option<PathBuf> {
    xdg_config_base(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

#[cfg(not(any(windows, unix)))]
fn config_base() -> Option<PathBuf> {
    None
}

/// An environment value is usable as a base only when present, non-empty
/// and absolute (the XDG specification requires absolute paths; the same
/// rule everywhere keeps a stray relative value from scattering
/// settings across whatever directory the app was launched from).
#[allow(dead_code)] // Each platform uses only some of these helpers.
fn absolute_nonempty(value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    if path.as_os_str().is_empty() || !path.is_absolute() {
        None
    } else {
        Some(path)
    }
}

#[allow(dead_code)]
fn windows_config_base(appdata: Option<OsString>) -> Option<PathBuf> {
    absolute_nonempty(appdata)
}

#[allow(dead_code)]
fn macos_config_base(home: Option<OsString>) -> Option<PathBuf> {
    absolute_nonempty(home).map(|home| home.join("Library").join("Application Support"))
}

#[allow(dead_code)]
fn xdg_config_base(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    if let Some(base) = absolute_nonempty(xdg_config_home) {
        return Some(base);
    }
    absolute_nonempty(home).map(|home| home.join(".config"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ValidationProfile;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Settings with every field away from its default.
    fn full_settings() -> Settings {
        Settings {
            language: Language::Es,
            camera_index: 2,
            profile: Some(ValidationProfile::ean13().to_line()),
            auto_continuous: true,
            auto_copy: true,
            wedge_enter: true,
            symbology: SymbologyChoice::Gs1Gtin14,
            dispatch_csv: Some(PathBuf::from("out").join("scans=2026.csv")),
            dispatch_url: Some("http://127.0.0.1:8080/scans?src=cam".to_owned()),
            export_dir: Some(PathBuf::from("labels").join("print ready")),
        }
    }

    fn parse_err(text: &str) -> SettingsError {
        Settings::parse(text).expect_err("parse must fail")
    }

    fn assert_invalid(text: &str, expected_key: &'static str) {
        match parse_err(text) {
            SettingsError::InvalidValue { key, .. } => {
                assert_eq!(key, expected_key, "input: {text:?}")
            }
            other => panic!("expected InvalidValue for {text:?}, got {other:?}"),
        }
    }

    fn assert_malformed(text: &str, expected_line: usize) {
        match parse_err(text) {
            SettingsError::MalformedLine { line, .. } => {
                assert_eq!(line, expected_line, "input: {text:?}")
            }
            other => panic!("expected MalformedLine for {text:?}, got {other:?}"),
        }
    }

    #[test]
    fn defaults_preserve_original_behaviour() {
        let settings = Settings::default();
        assert_eq!(settings.language, Language::En);
        assert_eq!(settings.camera_index, 0);
        assert_eq!(settings.profile, None); // None means generic.
        assert!(!settings.auto_continuous);
        assert!(!settings.auto_copy);
        assert!(!settings.wedge_enter);
        assert_eq!(settings.symbology, SymbologyChoice::Code128Numeric);
        assert_eq!(settings.dispatch_csv, None);
        assert_eq!(settings.dispatch_url, None);
        assert_eq!(settings.export_dir, None);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn serialize_defaults_is_exact_and_omits_none_keys() {
        let expected = "settings:v1\n\
            language=en\n\
            camera_index=0\n\
            auto_continuous=false\n\
            auto_copy=false\n\
            wedge_enter=false\n\
            symbology=code128-numeric\n";
        let serialized = Settings::default().serialize();
        assert_eq!(serialized, expected);
        assert!(!serialized.contains("profile="));
        assert!(!serialized.contains("dispatch_"));
        assert!(!serialized.contains("export_dir="));
    }

    #[test]
    fn round_trip_full_settings_and_stable_formatting() {
        let original = full_settings();
        let serialized = original.serialize();
        assert!(serialized.contains("language=es\n"), "{serialized}");
        assert!(serialized.contains("camera_index=2\n"), "{serialized}");
        // The profile value keeps its own '=' fields intact (split is on
        // the first '=' of the settings line only).
        assert!(
            serialized.contains(&format!(
                "profile={}\n",
                ValidationProfile::ean13().to_line()
            )),
            "{serialized}"
        );
        assert!(
            serialized.contains("symbology=gs1-gtin14\n"),
            "{serialized}"
        );
        assert!(
            serialized.contains("dispatch_url=http://127.0.0.1:8080/scans?src=cam\n"),
            "{serialized}"
        );

        let restored = Settings::parse(&serialized).unwrap();
        assert_eq!(restored, original);
        assert_eq!(restored.serialize(), serialized);
    }

    #[test]
    fn round_trip_every_language_and_symbology_token() {
        for language in [Language::En, Language::Es] {
            for symbology in [
                SymbologyChoice::Code128Numeric,
                SymbologyChoice::Code128B,
                SymbologyChoice::Ean13,
                SymbologyChoice::Code39,
                SymbologyChoice::Gs1Gtin14,
            ] {
                assert_eq!(Language::from_token(language.token()), Some(language));
                assert_eq!(
                    SymbologyChoice::from_token(symbology.token()),
                    Some(symbology)
                );
                let settings = Settings {
                    language,
                    symbology,
                    ..Settings::default()
                };
                assert_eq!(Settings::parse(&settings.serialize()).unwrap(), settings);
            }
        }
    }

    #[test]
    fn header_only_and_partial_files_fill_defaults() {
        assert_eq!(
            Settings::parse("settings:v1\n").unwrap(),
            Settings::default()
        );
        assert_eq!(Settings::parse("settings:v1").unwrap(), Settings::default());

        let partial = Settings::parse("settings:v1\nlanguage=es\ncamera_index=255\n").unwrap();
        assert_eq!(partial.language, Language::Es);
        assert_eq!(partial.camera_index, 255);
        assert_eq!(
            partial,
            Settings {
                language: Language::Es,
                camera_index: 255,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn crlf_and_bom_are_accepted_on_read() {
        let parsed =
            Settings::parse("\u{feff}settings:v1\r\nlanguage=es\r\nauto_copy=true\r\n").unwrap();
        assert_eq!(parsed.language, Language::Es);
        assert!(parsed.auto_copy);
    }

    #[test]
    fn wrong_or_missing_header_is_unsupported_version() {
        for text in [
            "",
            "language=en\n",
            "settings:v2\n",
            "settings:v1 \n",
            "Settings:v1\n",
        ] {
            match parse_err(text) {
                SettingsError::UnsupportedVersion { .. } => {}
                other => panic!("expected UnsupportedVersion for {text:?}, got {other:?}"),
            }
        }
        match parse_err("settings:v2\nlanguage=es\n") {
            SettingsError::UnsupportedVersion { found } => assert_eq!(found, "settings:v2"),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn unknown_future_keys_are_ignored_even_when_duplicated() {
        let parsed = Settings::parse(
            "settings:v1\n\
             future_feature=on\n\
             future_feature=again\n\
             x_custom_2=a=b c\n\
             language=es\n",
        )
        .unwrap();
        assert_eq!(
            parsed,
            Settings {
                language: Language::Es,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn duplicate_known_keys_are_rejected() {
        for (text, expected_key) in [
            ("settings:v1\nlanguage=en\nlanguage=es\n", "language"),
            (
                "settings:v1\nauto_copy=true\nauto_copy=false\n",
                "auto_copy",
            ),
            (
                "settings:v1\ndispatch_csv=a.csv\ndispatch_csv=b.csv\n",
                "dispatch_csv",
            ),
        ] {
            match parse_err(text) {
                SettingsError::DuplicateKey { key } => assert_eq!(key, expected_key),
                other => panic!("expected DuplicateKey for {text:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn invalid_values_for_known_keys_name_the_key() {
        let cases: &[(&str, &'static str)] = &[
            ("language=fr", "language"),
            ("language=EN", "language"),
            ("language=", "language"),
            ("language= en", "language"),
            ("camera_index=", "camera_index"),
            ("camera_index=-1", "camera_index"),
            ("camera_index=+1", "camera_index"),
            ("camera_index=01", "camera_index"),
            ("camera_index=1.0", "camera_index"),
            ("camera_index=256", "camera_index"),
            ("camera_index=99999999999999999999", "camera_index"),
            ("auto_continuous=yes", "auto_continuous"),
            ("auto_copy=1", "auto_copy"),
            ("wedge_enter=True", "wedge_enter"),
            ("symbology=qr", "symbology"),
            ("symbology=code128", "symbology"),
            ("profile=", "profile"),
            ("profile= padded", "profile"),
            ("dispatch_url=", "dispatch_url"),
            ("dispatch_url=https://example.com/hook", "dispatch_url"),
            ("dispatch_url=ftp://example.com", "dispatch_url"),
            ("dispatch_url=http://", "dispatch_url"),
            ("dispatch_url=http:///path", "dispatch_url"),
            ("dispatch_url=http://exa mple.com", "dispatch_url"),
            ("dispatch_csv=", "dispatch_csv"),
            ("export_dir=", "export_dir"),
        ];
        for (line, key) in cases {
            assert_invalid(&format!("settings:v1\n{line}\n"), key);
        }
        // Boundary values that must still pass.
        for line in [
            "camera_index=0",
            "camera_index=255",
            "dispatch_url=http://localhost",
            "dispatch_url=http://192.168.1.10:9000/hook?a=b",
            "dispatch_csv=out=1.csv",
        ] {
            Settings::parse(&format!("settings:v1\n{line}\n")).unwrap();
        }
        let parsed = Settings::parse("settings:v1\ndispatch_csv=out=1.csv\n").unwrap();
        assert_eq!(parsed.dispatch_csv, Some(PathBuf::from("out=1.csv")));
    }

    #[test]
    fn malformed_lines_report_their_line_number() {
        assert_malformed("settings:v1\nlanguageen\n", 2); // No '='.
        assert_malformed("settings:v1\n\nlanguage=en\n", 2); // Blank line.
        assert_malformed("settings:v1\n# comment\n", 2); // Comments unsupported.
        assert_malformed("settings:v1\nLanguage=en\n", 2); // Uppercase key.
        assert_malformed("settings:v1\nlanguage =en\n", 2); // Space in key.
        assert_malformed("settings:v1\n=en\n", 2); // Empty key.
        assert_malformed("settings:v1\nauto_copy=true\t\n", 2); // Tab control char.
        assert_malformed("settings:v1\nlanguage=en\nbad line here\n", 3);
    }

    #[test]
    fn length_caps_reject_oversized_values_and_lines() {
        let long_profile = "x".repeat(MAX_PROFILE_BYTES + 1);
        assert_invalid(&format!("settings:v1\nprofile={long_profile}\n"), "profile");
        let max_profile = "x".repeat(MAX_PROFILE_BYTES);
        Settings::parse(&format!("settings:v1\nprofile={max_profile}\n")).unwrap();

        let long_url = format!("http://{}", "a".repeat(MAX_URL_BYTES));
        assert_invalid(
            &format!("settings:v1\ndispatch_url={long_url}\n"),
            "dispatch_url",
        );

        let long_path = "p".repeat(MAX_PATH_BYTES + 1);
        assert_invalid(
            &format!("settings:v1\ndispatch_csv={long_path}\n"),
            "dispatch_csv",
        );

        // Even an unknown key cannot smuggle an unbounded line through.
        let long_line = format!("settings:v1\nfuture_key={}\n", "y".repeat(MAX_LINE_BYTES));
        assert_malformed(&long_line, 2);
    }

    #[test]
    fn profile_is_stored_opaquely_for_profile_rs_to_judge() {
        // Settings validates charset/length only: this is not a parseable
        // profile line, and rejecting it is from_line's job at load time.
        let parsed = Settings::parse("settings:v1\nprofile=not-a-real-profile\n").unwrap();
        assert_eq!(parsed.profile.as_deref(), Some("not-a-real-profile"));
        assert!(ValidationProfile::from_line("not-a-real-profile").is_err());

        let generic = ValidationProfile::generic().to_line();
        let parsed = Settings::parse(&format!("settings:v1\nprofile={generic}\n")).unwrap();
        assert_eq!(parsed.profile.as_deref(), Some(generic.as_str()));
        assert_eq!(
            ValidationProfile::from_line(&generic).unwrap(),
            ValidationProfile::generic()
        );
    }

    /// Unique temporary directory per test (pid + counter, like the
    /// `%TEMP%` pattern in `export.rs` tests), removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "webcam-barcode-settings-{}-{label}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn load_from_missing_file_returns_defaults() {
        let dir = TempDir::new("missing");
        let missing = dir.path().join("no-such-dir").join(FILE_NAME);
        assert_eq!(Settings::load_from(&missing).unwrap(), Settings::default());
    }

    #[test]
    fn load_from_a_directory_is_an_io_error_not_defaults() {
        let dir = TempDir::new("is-dir");
        match Settings::load_from(dir.path()) {
            Err(SettingsError::Io(_)) => {}
            other => panic!("expected Io error, got {other:?}"),
        }
    }

    #[test]
    fn save_then_load_round_trips_and_creates_directories() {
        let dir = TempDir::new("roundtrip");
        let path = dir.path().join("nested").join("deeper").join(FILE_NAME);
        let original = full_settings();
        original.save_to(&path).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original.serialize()
        );
        assert_eq!(Settings::load_from(&path).unwrap(), original);

        // The rename consumed the temporary file: only settings.txt stays.
        let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [FILE_NAME.to_owned()]);

        // A second save atomically replaces the first.
        let mut changed = original.clone();
        changed.language = Language::En;
        changed.dispatch_url = None;
        changed.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), changed);
    }

    #[test]
    fn save_to_rejects_invalid_settings_without_writing() {
        let dir = TempDir::new("invalid-save");
        let path = dir.path().join(FILE_NAME);

        let https = Settings {
            dispatch_url: Some("https://example.com/hook".to_owned()),
            ..Settings::default()
        };
        match https.save_to(&path) {
            Err(SettingsError::InvalidValue { key, .. }) => assert_eq!(key, "dispatch_url"),
            other => panic!("expected InvalidValue, got {other:?}"),
        }
        assert!(!path.exists());

        let newline_profile = Settings {
            profile: Some("profile:v1\ninjected=line".to_owned()),
            ..Settings::default()
        };
        match newline_profile.save_to(&path) {
            Err(SettingsError::InvalidValue { key, .. }) => assert_eq!(key, "profile"),
            other => panic!("expected InvalidValue, got {other:?}"),
        }
        assert!(!path.exists());

        let empty_csv = Settings {
            dispatch_csv: Some(PathBuf::new()),
            ..Settings::default()
        };
        assert!(matches!(
            empty_csv.save_to(&path),
            Err(SettingsError::InvalidValue {
                key: "dispatch_csv",
                ..
            })
        ));
        assert!(!path.exists());
    }

    #[test]
    fn error_display_mentions_key_and_line() {
        assert!(
            parse_err("settings:v1\nlanguage=fr\n")
                .to_string()
                .contains("language")
        );
        assert!(
            parse_err("settings:v1\nnope\n")
                .to_string()
                .contains("line 2")
        );
        assert!(parse_err("").to_string().contains(HEADER));
    }

    #[test]
    fn path_from_joins_app_dir_and_file_name() {
        let base = Path::new("config-base");
        let joined = path_from(base);
        assert_eq!(joined, base.join(APP_DIR_NAME).join(FILE_NAME));
        assert_eq!(joined.file_name().unwrap(), FILE_NAME);
        assert_eq!(joined.parent().unwrap().file_name().unwrap(), APP_DIR_NAME);
    }

    #[test]
    fn config_base_helpers_take_injected_env_values() {
        let abs = std::env::temp_dir();
        let abs_os = abs.as_os_str().to_owned();

        assert_eq!(windows_config_base(Some(abs_os.clone())), Some(abs.clone()));
        assert_eq!(windows_config_base(None), None);
        assert_eq!(windows_config_base(Some(OsString::new())), None);
        assert_eq!(windows_config_base(Some(OsString::from("relative"))), None);

        assert_eq!(
            macos_config_base(Some(abs_os.clone())),
            Some(abs.join("Library").join("Application Support"))
        );
        assert_eq!(macos_config_base(None), None);

        // A valid absolute XDG dir wins; a relative one is ignored per the
        // XDG specification and HOME/.config takes over.
        let xdg = abs.join("xdg");
        assert_eq!(
            xdg_config_base(Some(xdg.as_os_str().to_owned()), Some(abs_os.clone())),
            Some(xdg)
        );
        assert_eq!(
            xdg_config_base(Some(OsString::from("relative")), Some(abs_os.clone())),
            Some(abs.join(".config"))
        );
        assert_eq!(
            xdg_config_base(None, Some(abs_os.clone())),
            Some(abs.join(".config"))
        );
        assert_eq!(xdg_config_base(None, None), None);
        assert_eq!(
            xdg_config_base(None, Some(OsString::from("relative"))),
            None
        );
    }

    #[test]
    fn default_path_when_present_points_at_the_settings_file() {
        // Environment dependent by nature: only shape-check the Some case.
        if let Some(path) = default_path() {
            assert!(path.is_absolute(), "{path:?}");
            assert_eq!(path.file_name().unwrap(), FILE_NAME);
            assert_eq!(path.parent().unwrap().file_name().unwrap(), APP_DIR_NAME);
        }
    }
}
