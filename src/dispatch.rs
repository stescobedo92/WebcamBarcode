//! Optional delivery of a user-confirmed generated value to a destination system.
//!
//! This module is strictly opt-in: nothing is sent unless the caller
//! explicitly constructs a [`Target`] and calls [`dispatch`],
//! [`dispatch_csv`], or [`dispatch_http`]. The application keeps dispatch
//! disabled by default and must only call this module after the user has
//! confirmed the value (for example after pressing the generate action for
//! that value; never automatically after OCR or camera detection alone).
//!
//! # No automatic retries
//!
//! This module never retries a failed delivery silently. A duplicate send
//! (the destination stored the value, but the acknowledgement was lost) is
//! worse than a visible failure, so every call attempts delivery exactly
//! once and reports any failure as a [`DispatchError`] for the caller to
//! show to the user. The `sequence` field in [`DispatchRecord`] lets a
//! destination that does support idempotency deduplicate on its side.
//!
//! # Security limits
//!
//! [`Target::HttpPost`] uses plain HTTP because the standard library has no
//! TLS stack. `https://` URLs are therefore rejected with the honest
//! [`DispatchError::TlsUnsupported`] error instead of silently downgrading
//! to HTTP. Use HTTP delivery only on a trusted network (localhost or a
//! private LAN). Embedded credentials (`user:pass@host`) are rejected, and
//! redirects are never followed: a `3xx` response is reported as
//! [`DispatchError::HttpStatus`].
//!
//! # Threading
//!
//! Delivery performs blocking file or network I/O. Call it from outside
//! the UI thread, or use a short `timeout` for HTTP delivery, and surface
//! the returned error visibly instead of discarding it.

use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{Ipv6Addr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Maximum number of bytes read from an HTTP response before giving up with
/// [`DispatchError::ResponseTooLarge`].
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Default TCP port for HTTP targets without an explicit port.
const DEFAULT_HTTP_PORT: u16 = 80;

/// CSV header written when a CSV target file is created or found empty.
const CSV_HEADER: &str = "value,symbology,sequence,unix_secs";

/// One generated value to deliver to a destination system.
///
/// The `value` string is delivered exactly as provided: leading zeros and
/// all other characters are preserved. The caller supplies `unix_secs` so
/// that records stay deterministic and testable; use [`now_unix_secs`] if
/// the current time is wanted. This module never reads the clock implicitly
/// anywhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchRecord {
    /// Generated barcode value, delivered verbatim.
    pub value: String,
    /// Symbology name, for example `"Code128"`.
    pub symbology: String,
    /// Caller-assigned monotonically increasing sequence number.
    pub sequence: u64,
    /// Generation time as whole seconds since the Unix epoch.
    pub unix_secs: u64,
}

impl DispatchRecord {
    /// Builds a record from its fields.
    pub fn new(
        value: impl Into<String>,
        symbology: impl Into<String>,
        sequence: u64,
        unix_secs: u64,
    ) -> Self {
        Self {
            value: value.into(),
            symbology: symbology.into(),
            sequence,
            unix_secs,
        }
    }
}

/// Current time as whole seconds since the Unix epoch.
///
/// Returns `0` if the system clock is set before the Unix epoch. This is
/// the only place this module reads the clock; [`DispatchRecord`] carries
/// its timestamp explicitly.
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// A validated-enough description of where a record should be delivered.
///
/// Prefer the [`Target::csv`] and [`Target::http`] constructors. The
/// variants are public, so [`dispatch`] and [`dispatch_http`] validate HTTP
/// URLs again before connecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Append one CSV row per record to this file.
    CsvFile(PathBuf),
    /// POST the record as JSON to this plain-HTTP URL.
    HttpPost {
        /// Validated `http://host[:port]/path` URL.
        url: String,
    },
}

impl Target {
    /// Builds a CSV file target appending to `path`.
    pub fn csv(path: impl Into<PathBuf>) -> Self {
        Self::CsvFile(path.into())
    }

    /// Builds an HTTP POST target after validating `url`.
    ///
    /// Rejects `https://` with [`DispatchError::TlsUnsupported`], embedded
    /// credentials, a missing host, a port outside `1..=65535`, and spaces
    /// or control characters anywhere in the URL.
    pub fn http(url: impl Into<String>) -> Result<Self, DispatchError> {
        let url = url.into();
        parse_http_url(&url)?;
        Ok(Self::HttpPost { url })
    }
}

/// Failure modes of a single delivery attempt.
#[derive(Debug)]
pub enum DispatchError {
    /// The target was rejected before any I/O, with a static reason.
    InvalidTarget(&'static str),
    /// An `https://` target was requested, but this std-only build has no
    /// TLS stack. The request is never silently downgraded to HTTP.
    TlsUnsupported,
    /// File or network I/O failed (including connect and read/write
    /// timeouts).
    Io(io::Error),
    /// The HTTP endpoint answered with a non-`2xx` status. Redirects
    /// (`3xx`) are reported this way instead of being followed.
    HttpStatus(u16),
    /// The HTTP response exceeded [`MAX_RESPONSE_BYTES`].
    ResponseTooLarge,
    /// The HTTP response did not start with a valid status line.
    InvalidResponse,
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTarget(reason) => write!(f, "invalid dispatch target: {reason}"),
            Self::TlsUnsupported => write!(
                f,
                "https targets are not supported: this build has no TLS stack; \
                 use http on a trusted network or a CSV file target"
            ),
            Self::Io(error) => write!(f, "dispatch I/O failed: {error}"),
            Self::HttpStatus(status) => {
                write!(f, "dispatch endpoint returned HTTP status {status}")
            }
            Self::ResponseTooLarge => {
                write!(f, "dispatch response exceeded {MAX_RESPONSE_BYTES} bytes")
            }
            Self::InvalidResponse => write!(f, "dispatch endpoint returned an invalid response"),
        }
    }
}

impl std::error::Error for DispatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for DispatchError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Delivers `record` to `target` exactly once. No automatic retries are
/// ever attempted: see the module documentation for why.
///
/// `timeout` bounds HTTP connect, write, and read operations. It is
/// ignored for CSV targets, which perform one local append.
pub fn dispatch(
    target: &Target,
    record: &DispatchRecord,
    timeout: Duration,
) -> Result<(), DispatchError> {
    match target {
        Target::CsvFile(path) => dispatch_csv(path, record),
        Target::HttpPost { url } => dispatch_http(url, record, timeout),
    }
}

/// Appends `record` as one CSV row to `path`, creating the file if needed.
///
/// The header `value,symbology,sequence,unix_secs` is written only when
/// the file is empty (length `0`) at open time, which covers both a newly
/// created file and a pre-existing empty file. Fields use minimal RFC 4180
/// escaping: a field is quoted only when it contains a comma, a double
/// quote, or a line break, and embedded quotes are doubled. Every line
/// ends with CRLF and the file is flushed before returning.
///
/// The empty-file check reads the opened file's metadata, so a single
/// writer is assumed: two processes appending to the same brand-new file
/// at the same instant could each write the header.
pub fn dispatch_csv(path: &Path, record: &DispatchRecord) -> Result<(), DispatchError> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let needs_header = file.metadata()?.len() == 0;
    let mut out = String::new();
    if needs_header {
        out.push_str(CSV_HEADER);
        out.push_str("\r\n");
    }
    out.push_str(&csv_row(record));
    out.push_str("\r\n");
    file.write_all(out.as_bytes())?;
    file.flush()?;
    Ok(())
}

/// POSTs `record` as JSON to a plain-HTTP `url`, exactly once.
///
/// The URL is validated with the same rules as [`Target::http`] before any
/// connection. The request is minimal HTTP/1.1 over [`TcpStream`] with
/// `Host`, `Content-Type: application/json`, `Content-Length`, and
/// `Connection: close` headers. The host is resolved with the standard
/// [`ToSocketAddrs`] implementation, so `localhost`, IP literals, and LAN
/// hostnames work, and `timeout` bounds connect, read, and write calls.
/// The response is read up to [`MAX_RESPONSE_BYTES`]; only `2xx` statuses
/// succeed, and redirects are never followed.
pub fn dispatch_http(
    url: &str,
    record: &DispatchRecord,
    timeout: Duration,
) -> Result<(), DispatchError> {
    if timeout.is_zero() {
        return Err(DispatchError::InvalidTarget(
            "timeout must be greater than zero",
        ));
    }
    let parsed = parse_http_url(url)?;
    let mut stream = connect(&parsed, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let _ = stream.set_nodelay(true);

    let body = build_json_body(record);
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        parsed.path_and_query,
        parsed.authority,
        body.len(),
        body
    );
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);

    let response = read_response(&mut stream)?;
    let status = parse_status(&response)?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(DispatchError::HttpStatus(status))
    }
}

/// Connects to the first resolvable address for `parsed` with a timeout.
///
/// Trying the next resolved address after a failed connect is address
/// selection, not a retry: no request bytes have been sent at that point,
/// so the record can never be delivered twice this way.
fn connect(parsed: &ParsedHttpUrl, timeout: Duration) -> Result<TcpStream, DispatchError> {
    let mut last_error: Option<io::Error> = None;
    for address in (parsed.host.as_str(), parsed.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(DispatchError::Io(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "host resolved to no addresses")
    })))
}

/// Reads until the peer closes the connection, bounded to
/// [`MAX_RESPONSE_BYTES`]. The request asks for `Connection: close`, so a
/// well-behaved peer always reaches end-of-stream; a peer that keeps the
/// connection open surfaces as a read timeout instead of hanging forever.
fn read_response(stream: &mut TcpStream) -> Result<Vec<u8>, DispatchError> {
    let mut response = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(response);
        }
        if response.len() + read > MAX_RESPONSE_BYTES {
            return Err(DispatchError::ResponseTooLarge);
        }
        response.extend_from_slice(&buffer[..read]);
    }
}

/// Extracts the status code from an HTTP/1.0 or HTTP/1.1 status line.
fn parse_status(response: &[u8]) -> Result<u16, DispatchError> {
    let line_end = response
        .iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(response.len());
    let mut line = &response[..line_end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    let text = std::str::from_utf8(line).map_err(|_| DispatchError::InvalidResponse)?;
    let mut parts = text.splitn(3, ' ');
    match parts.next() {
        Some("HTTP/1.1") | Some("HTTP/1.0") => {}
        _ => return Err(DispatchError::InvalidResponse),
    }
    let status: u16 = parts
        .next()
        .and_then(|token| token.parse().ok())
        .ok_or(DispatchError::InvalidResponse)?;
    if !(100..=599).contains(&status) {
        return Err(DispatchError::InvalidResponse);
    }
    Ok(status)
}

/// Builds the JSON request body with the record fields in fixed order.
fn build_json_body(record: &DispatchRecord) -> String {
    format!(
        "{{\"value\":\"{}\",\"symbology\":\"{}\",\"sequence\":{},\"unix_secs\":{}}}",
        json_escape(&record.value),
        json_escape(&record.symbology),
        record.sequence,
        record.unix_secs
    )
}

/// Escapes a string for inclusion inside a JSON string literal. Double
/// quotes and backslashes get a backslash prefix and every control
/// character (including DEL) becomes a `\u00XX` sequence.
fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ch if ch.is_control() => {
                out.push_str(&format!("\\u{:04X}", u32::from(ch)));
            }
            ch => out.push(ch),
        }
    }
    out
}

/// Builds one CSV row without its trailing CRLF.
fn csv_row(record: &DispatchRecord) -> String {
    format!(
        "{},{},{},{}",
        csv_escape(&record.value),
        csv_escape(&record.symbology),
        record.sequence,
        record.unix_secs
    )
}

/// Applies minimal RFC 4180 quoting to one CSV field.
fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// A plain-HTTP URL split into the pieces needed to connect and send one
/// request line, after all validation rules have passed.
struct ParsedHttpUrl {
    /// Host for resolution: a hostname, IPv4 literal, or bare IPv6 literal
    /// without brackets.
    host: String,
    /// Resolved port, defaulting to [`DEFAULT_HTTP_PORT`].
    port: u16,
    /// Authority exactly as written in the URL, sent as the `Host` header.
    authority: String,
    /// Request target: path (at least `/`) plus optional query string.
    path_and_query: String,
}

/// Validates and splits a plain-HTTP URL.
///
/// `https://` fails with [`DispatchError::TlsUnsupported`]. Everything
/// else that is wrong fails with [`DispatchError::InvalidTarget`]: missing
/// or wrong scheme, embedded credentials, missing host, invalid host
/// characters, unbracketed IPv6 addresses, a port outside `1..=65535`,
/// fragments, and spaces or control characters anywhere in the URL.
fn parse_http_url(url: &str) -> Result<ParsedHttpUrl, DispatchError> {
    if url.is_empty() {
        return Err(DispatchError::InvalidTarget("url is empty"));
    }
    if url.chars().any(|ch| ch == ' ' || ch.is_control()) {
        return Err(DispatchError::InvalidTarget(
            "url must not contain spaces or control characters",
        ));
    }
    if url.contains('#') {
        return Err(DispatchError::InvalidTarget(
            "url fragments are not allowed",
        ));
    }
    if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        return Err(DispatchError::TlsUnsupported);
    }
    if !(url.len() >= 7 && url[..7].eq_ignore_ascii_case("http://")) {
        return Err(DispatchError::InvalidTarget("url must start with http://"));
    }
    let rest = &url[7..];
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    if authority.is_empty() {
        return Err(DispatchError::InvalidTarget("url host is required"));
    }
    if authority.contains('@') {
        return Err(DispatchError::InvalidTarget(
            "embedded credentials are not allowed in the url",
        ));
    }
    let (host, port) = parse_authority(authority)?;
    let path_and_query = if tail.is_empty() {
        "/".to_string()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_string()
    };
    if path_and_query
        .chars()
        .any(|ch| ch == ' ' || ch.is_control())
    {
        return Err(DispatchError::InvalidTarget(
            "url path must not contain spaces or control characters",
        ));
    }
    Ok(ParsedHttpUrl {
        host,
        port,
        authority: authority.to_string(),
        path_and_query,
    })
}

/// Splits an authority (`host`, `host:port`, `[ipv6]`, or `[ipv6]:port`)
/// into the host to resolve and its port.
fn parse_authority(authority: &str) -> Result<(String, u16), DispatchError> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let close = bracketed
            .find(']')
            .ok_or(DispatchError::InvalidTarget("ipv6 host must end with ]"))?;
        let host = &bracketed[..close];
        if host.parse::<Ipv6Addr>().is_err() {
            return Err(DispatchError::InvalidTarget(
                "bracketed host is not a valid ipv6 address",
            ));
        }
        let after = &bracketed[close + 1..];
        let port = if after.is_empty() {
            DEFAULT_HTTP_PORT
        } else if let Some(port_text) = after.strip_prefix(':') {
            parse_port(port_text)?
        } else {
            return Err(DispatchError::InvalidTarget(
                "unexpected characters after ipv6 host",
            ));
        };
        return Ok((host.to_string(), port));
    }
    if authority.matches(':').count() > 1 {
        return Err(DispatchError::InvalidTarget(
            "ipv6 hosts must be written in brackets",
        ));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port_text)) => (host, parse_port(port_text)?),
        None => (authority, DEFAULT_HTTP_PORT),
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_'))
        || !host.chars().any(|ch| ch.is_ascii_alphanumeric())
    {
        return Err(DispatchError::InvalidTarget("url host is invalid"));
    }
    Ok((host.to_string(), port))
}

/// Parses a decimal port in `1..=65535`.
fn parse_port(text: &str) -> Result<u16, DispatchError> {
    if text.is_empty() || !text.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(DispatchError::InvalidTarget("url port is invalid"));
    }
    let port: u32 = text
        .parse()
        .map_err(|_| DispatchError::InvalidTarget("url port is invalid"))?;
    if !(1..=65535).contains(&port) {
        return Err(DispatchError::InvalidTarget(
            "url port must be between 1 and 65535",
        ));
    }
    Ok(port as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static UNIQUE: AtomicU64 = AtomicU64::new(0);

    /// Unique temporary directory per test, removed on drop.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let unique = UNIQUE.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "webcam-barcode-dispatch-test-{}-{unique}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create temp test dir");
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_record() -> DispatchRecord {
        DispatchRecord::new("00123", "Code128", 1, 1_700_000_000)
    }

    #[test]
    fn csv_writes_header_once_and_appends() {
        let dir = TestDir::new();
        let path = dir.join("out.csv");
        dispatch_csv(&path, &sample_record()).expect("first csv dispatch");
        let second = DispatchRecord::new("00456", "Ean13", 2, 1_700_000_060);
        dispatch_csv(&path, &second).expect("second csv dispatch");

        let content = std::fs::read_to_string(&path).expect("read csv");
        assert_eq!(
            content,
            "value,symbology,sequence,unix_secs\r\n00123,Code128,1,1700000000\r\n00456,Ean13,2,1700000060\r\n"
        );
        assert_eq!(content.matches("value,symbology").count(), 1);
    }

    #[test]
    fn csv_escapes_comma_and_quotes_and_preserves_leading_zeros() {
        let dir = TestDir::new();
        let path = dir.join("escaped.csv");
        let record = DispatchRecord::new("0007", "Code, \"128\"", 3, 42);
        dispatch_csv(&path, &record).expect("csv dispatch");

        let content = std::fs::read_to_string(&path).expect("read csv");
        assert_eq!(
            content,
            "value,symbology,sequence,unix_secs\r\n0007,\"Code, \"\"128\"\"\",3,42\r\n"
        );
    }

    #[test]
    fn csv_escape_quotes_only_when_needed() {
        assert_eq!(csv_escape("plain"), "plain");
        assert_eq!(csv_escape("a,b"), "\"a,b\"");
        assert_eq!(csv_escape("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_escape("a\nb"), "\"a\nb\"");
        assert_eq!(csv_escape(""), "");
    }

    #[test]
    fn csv_header_written_for_pre_existing_empty_file_via_dispatch() {
        let dir = TestDir::new();
        let path = dir.join("empty.csv");
        std::fs::write(&path, b"").expect("create empty csv");
        let target = Target::csv(path.clone());
        dispatch(&target, &sample_record(), Duration::from_secs(1)).expect("dispatch csv");

        let content = std::fs::read_to_string(&path).expect("read csv");
        assert!(content.starts_with("value,symbology,sequence,unix_secs\r\n00123,"));
    }

    #[test]
    fn json_body_is_exact_and_escapes_strings() {
        assert_eq!(
            build_json_body(&sample_record()),
            "{\"value\":\"00123\",\"symbology\":\"Code128\",\"sequence\":1,\"unix_secs\":1700000000}"
        );
        let tricky = DispatchRecord::new("a\"b\\c\u{1}\n", "X", 9, 10);
        assert_eq!(
            build_json_body(&tricky),
            "{\"value\":\"a\\\"b\\\\c\\u0001\\u000A\",\"symbology\":\"X\",\"sequence\":9,\"unix_secs\":10}"
        );
    }

    #[test]
    fn now_unix_secs_is_positive() {
        assert!(now_unix_secs() > 0);
    }

    #[test]
    fn https_is_rejected_as_tls_unsupported() {
        assert!(matches!(
            Target::http("https://127.0.0.1/hook"),
            Err(DispatchError::TlsUnsupported)
        ));
        assert!(matches!(
            Target::http("HTTPS://example.local/hook"),
            Err(DispatchError::TlsUnsupported)
        ));
        let record = sample_record();
        assert!(matches!(
            dispatch_http(
                "https://127.0.0.1/hook",
                &record,
                Duration::from_millis(200)
            ),
            Err(DispatchError::TlsUnsupported)
        ));
    }

    #[test]
    fn invalid_urls_are_rejected() {
        let cases = [
            "http://user:pass@127.0.0.1/hook",
            "http://user@127.0.0.1/hook",
            "http:///hook",
            "http://",
            "http://127.0.0.1:70000/hook",
            "http://127.0.0.1:0/hook",
            "http://127.0.0.1:abc/hook",
            "http://127.0.0.1:/hook",
            "http://127.0.0.1/has space",
            "http://127.0.0.1/has\tcontrol",
            "http://127.0.0.1/hook#fragment",
            "127.0.0.1/hook",
            "ftp://127.0.0.1/hook",
            "",
        ];
        for url in cases {
            assert!(
                matches!(Target::http(url), Err(DispatchError::InvalidTarget(_))),
                "expected InvalidTarget for {url:?}"
            );
        }
    }

    #[test]
    fn valid_urls_parse() {
        let parsed = parse_http_url("http://localhost:8080/hook?source=test").expect("parse url");
        assert_eq!(parsed.host, "localhost");
        assert_eq!(parsed.port, 8080);
        assert_eq!(parsed.authority, "localhost:8080");
        assert_eq!(parsed.path_and_query, "/hook?source=test");

        let defaulted = parse_http_url("http://192.168.1.20").expect("parse url");
        assert_eq!(defaulted.port, 80);
        assert_eq!(defaulted.path_and_query, "/");

        let ipv6 = parse_http_url("http://[::1]:9000/x").expect("parse ipv6 url");
        assert_eq!(ipv6.host, "::1");
        assert_eq!(ipv6.port, 9000);
        assert_eq!(ipv6.authority, "[::1]:9000");
    }

    #[test]
    fn parse_status_accepts_valid_and_rejects_garbage() {
        assert_eq!(
            parse_status(b"HTTP/1.1 204 No Content\r\n\r\n").expect("status"),
            204
        );
        assert!(matches!(
            parse_status(b""),
            Err(DispatchError::InvalidResponse)
        ));
        assert!(matches!(
            parse_status(b"HELLO\r\n\r\n"),
            Err(DispatchError::InvalidResponse)
        ));
    }

    /// Starts a one-shot loopback HTTP server on an ephemeral port. The
    /// returned handle yields the full captured request text. Bounded
    /// reads and a captured `Content-Length` keep the server from hanging
    /// on the `Connection: close` request the client sends.
    fn serve_once(response: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let address = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set read timeout");
            let mut raw: Vec<u8> = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).expect("read request");
                if read == 0 {
                    break;
                }
                raw.extend_from_slice(&buffer[..read]);
                if let Some(header_end) = find_subsequence(&raw, b"\r\n\r\n") {
                    let header_text = String::from_utf8_lossy(&raw[..header_end]).to_string();
                    let content_length = header_text
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if name.trim().eq_ignore_ascii_case("Content-Length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if raw.len() >= header_end + 4 + content_length {
                        break;
                    }
                }
            }
            stream
                .write_all(response.as_bytes())
                .expect("write response");
            stream.flush().expect("flush response");
            String::from_utf8_lossy(&raw).to_string()
        });
        (format!("http://{address}/hook"), handle)
    }

    fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    #[test]
    fn http_posts_json_and_accepts_200() {
        let (url, server) =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let record = sample_record();
        dispatch_http(&url, &record, Duration::from_secs(5)).expect("http dispatch");

        let request = server.join().expect("server thread");
        assert!(
            request.starts_with("POST /hook HTTP/1.1\r\n"),
            "{request:?}"
        );
        assert!(request.contains("Host: 127.0.0.1:"), "{request:?}");
        assert!(
            request.contains("Content-Type: application/json\r\n"),
            "{request:?}"
        );
        let body = request
            .split("\r\n\r\n")
            .nth(1)
            .expect("request body separator");
        assert_eq!(
            body,
            "{\"value\":\"00123\",\"symbology\":\"Code128\",\"sequence\":1,\"unix_secs\":1700000000}"
        );
    }

    #[test]
    fn http_500_is_reported_as_http_status() {
        let (url, server) = serve_once(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let record = sample_record();
        let result = dispatch_http(&url, &record, Duration::from_secs(5));
        let _ = server.join().expect("server thread");
        assert!(matches!(result, Err(DispatchError::HttpStatus(500))));
    }

    #[test]
    fn http_redirect_is_not_followed() {
        let (url, server) = serve_once(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let record = sample_record();
        let result = dispatch_http(&url, &record, Duration::from_secs(5));
        let _ = server.join().expect("server thread");
        assert!(matches!(result, Err(DispatchError::HttpStatus(302))));
    }

    #[test]
    fn unified_dispatch_posts_to_http_target() {
        let (url, server) =
            serve_once("HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let target = Target::http(url).expect("valid target");
        dispatch(&target, &sample_record(), Duration::from_secs(5)).expect("unified dispatch");
        let request = server.join().expect("server thread");
        assert!(request.contains("\"value\":\"00123\""), "{request:?}");
    }
}
