//! Batch list parsing: turn pasted text or small `.csv` contents into
//! validated [`Digits`] rows, one barcode number per row.
//!
//! This module is a pure text parser. It never reads files or the network;
//! the caller supplies the whole text (a paste buffer or file contents it
//! already read) and gets back a [`BatchParse`].
//!
//! # Accepted input
//!
//! - Plain pasted text, one value per line.
//! - CSV-like text using either `,` or `;` as the separator (Excel in
//!   Spanish locales exports `;`). The separator is detected once, from the
//!   first non-blank line, and then applies to the whole batch: if that line
//!   contains `;` the separator is `;`, otherwise if it contains `,` the
//!   separator is `,`, otherwise there is no separator and each whole line
//!   is a single cell. When a separator exists, only one column is used and
//!   the remaining columns are ignored.
//! - Line endings may be LF or CRLF (via [`str::lines`]). A lone CR is not
//!   a line ending. One leading UTF-8 BOM is skipped, because spreadsheet
//!   exports commonly carry it; it is never part of a value.
//! - An optional header: if any cell of the first non-blank line, after
//!   trimming, unquoting, lower-casing and accent folding (see below),
//!   equals `number`, `numero`, `code` or `codigo`, that whole line is the
//!   header, the first such cell selects the value column, and the line is
//!   neither a data row nor counted in the summary. Without a header the
//!   first column is used. Accent folding is deliberately simple: common
//!   accented vowels fold to `a e i o u`, `ñ` to `n` and `ç` to `c`, so
//!   `Número` and `CÓDIGO` match. Only the first non-blank line can be a
//!   header, and only those four exact names are recognized.
//! - Blank lines (empty or whitespace only) are counted in
//!   [`BatchSummary::blank`] and produce no row. A line that only holds a
//!   separator such as `;` is not blank: it is a row whose value cell is
//!   empty, hence `Invalid(Empty)`.
//!
//! # Whitespace and validation
//!
//! Validation is always [`Digits::parse`], which never repairs its input.
//! The one concession this layer makes, as a CSV/paste artifact only, is
//! trimming whitespace *around* the selected cell before validating it:
//! ` 0123 ` yields the digits `0123`. Whitespace *inside* the cell is
//! untouched, so `01 23` is `Invalid(Characters)`. In separator-less text
//! the whole line is the cell, so the same outer trim applies there.
//! Leading zeros are preserved exactly, and `001` and `01` are different
//! values, never duplicates of each other.
//!
//! If the selected column is missing from a shorter row, the value is the
//! empty string and the row is `Invalid(Empty)`.
//!
//! # Quotes: minimal, honest support
//!
//! If a trimmed cell is fully wrapped in double quotes, one layer of
//! quotes is removed and the contents are validated verbatim: `"0123"`
//! yields `0123`, while `" 0123 "` is invalid because the spaces inside
//! the quotes are part of the value. Nothing else about quoting is
//! supported: no separators embedded in quotes (splitting happens before
//! unquoting, so `"01,23"` breaks into broken cells and the row is
//! invalid), no escaped `""` quotes, no newlines inside quotes, and no
//! single-quote quoting. An unbalanced quote is left in place and fails
//! validation as `Invalid(Characters)`.
//!
//! # Duplicates and errors
//!
//! The first row with a given valid value is [`RowStatus::Valid`]; any
//! later row with the exact same value is
//! [`RowStatus::DuplicateOf`] pointing at that first row's original line.
//! Invalid rows are never duplicates, however often they repeat.
//!
//! A bad row never makes [`parse_batch`] fail. The only errors are the two
//! global limits below, reported as [`BatchError`] before any result is
//! returned.

use std::collections::HashMap;
use std::fmt;

use crate::number::{Digits, Invalid};

/// Maximum number of data rows (non-blank lines, excluding a header) in one
/// batch. Ten thousand barcodes is far beyond any sheet a user would paste
/// or print from this app, while keeping the parsed rows and the later
/// rendering work bounded.
pub const MAX_ROWS: usize = 10_000;

/// Maximum input size in bytes. At [`MAX_ROWS`] rows this allows about
/// 100 bytes per row, comfortably above 48 digits plus separator, extra
/// CSV columns and a line ending. Anything larger is almost certainly the
/// wrong file, and refusing it up front bounds every allocation below.
pub const MAX_INPUT_BYTES: usize = 1 << 20; // 1 MiB

/// Header names that select the value column, after lower-casing and the
/// simple accent folding described in the module docs.
const HEADER_NAMES: [&str; 4] = ["number", "numero", "code", "codigo"];

/// The only failures of [`parse_batch`]: global input limits. A malformed
/// row is reported per row in [`RowStatus::Invalid`], never here.
#[derive(Debug, PartialEq, Eq)]
pub enum BatchError {
    /// `text.len()` exceeded [`MAX_INPUT_BYTES`].
    InputTooLarge { len: usize, max: usize },
    /// The batch holds more than [`MAX_ROWS`] data rows.
    TooManyRows { max: usize },
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { len, max } => {
                write!(f, "batch input is {len} bytes, over the {max} byte limit")
            }
            Self::TooManyRows { max } => {
                write!(f, "batch has more than {max} rows")
            }
        }
    }
}

impl std::error::Error for BatchError {}

/// Outcome of one data row.
#[derive(Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// First occurrence of a valid value.
    Valid(Digits),
    /// The selected cell failed [`Digits::parse`].
    Invalid(Invalid),
    /// Same valid value as an earlier row; `line` is that row's original
    /// 1-based line number.
    DuplicateOf { line: usize },
}

/// One non-blank, non-header line of the input.
#[derive(Debug, PartialEq, Eq)]
pub struct BatchRow {
    /// 1-based line number in the original text, counting blank lines and
    /// the header, so the UI can point at the exact source line.
    pub line: usize,
    /// The original line, without its LF/CRLF terminator and otherwise
    /// untouched (no trimming), for display next to any problem.
    pub raw: String,
    pub status: RowStatus,
}

/// Row counts for a batch. `total == valid + invalid + duplicates` and
/// equals `rows.len()`; blank lines and a header line are not in `total`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchSummary {
    pub total: usize,
    pub valid: usize,
    pub invalid: usize,
    pub blank: usize,
    pub duplicates: usize,
}

/// A parsed batch: every data row in original order, plus its summary.
#[derive(Debug, PartialEq, Eq)]
pub struct BatchParse {
    pub rows: Vec<BatchRow>,
    pub summary: BatchSummary,
}

impl BatchParse {
    /// Valid values in original order, deduplicated: one entry per
    /// [`RowStatus::Valid`] row. This is what "generate the batch" should
    /// normally consume, so each distinct barcode is produced once.
    pub fn valid_values(&self) -> Vec<&Digits> {
        self.rows
            .iter()
            .filter_map(|row| match &row.status {
                RowStatus::Valid(digits) => Some(digits),
                RowStatus::Invalid(_) | RowStatus::DuplicateOf { .. } => None,
            })
            .collect()
    }

    /// Valid values in original order, one entry per valid *or duplicate*
    /// row, so a repeated value appears as many times as it was listed. A
    /// duplicate entry borrows the [`Digits`] of its first occurrence.
    /// Callers that must honor repeated entries (for example printing one
    /// label per listed row) use this instead of [`Self::valid_values`].
    pub fn valid_values_including_duplicates(&self) -> Vec<&Digits> {
        let mut first_by_line: HashMap<usize, &Digits> = HashMap::new();
        let mut values = Vec::new();
        for row in &self.rows {
            match &row.status {
                RowStatus::Valid(digits) => {
                    first_by_line.insert(row.line, digits);
                    values.push(digits);
                }
                RowStatus::DuplicateOf { line } => {
                    if let Some(digits) = first_by_line.get(line) {
                        values.push(digits);
                    }
                }
                RowStatus::Invalid(_) => {}
            }
        }
        values
    }
}

/// Parse a whole batch from `text`. See the module docs for the exact
/// format. Fails only on the global limits in [`BatchError`].
pub fn parse_batch(text: &str) -> Result<BatchParse, BatchError> {
    if text.len() > MAX_INPUT_BYTES {
        return Err(BatchError::InputTooLarge {
            len: text.len(),
            max: MAX_INPUT_BYTES,
        });
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();

    let first = lines.iter().position(|line| !line.trim().is_empty());
    let (separator, column, header) = match first {
        None => (None, 0, None),
        Some(index) => {
            let separator = detect_separator(lines[index]);
            let header_column = split_cells(lines[index], separator)
                .iter()
                .position(|cell| is_header_name(cell));
            match header_column {
                Some(column) => (separator, column, Some(index)),
                None => (separator, 0, None),
            }
        }
    };

    let mut rows: Vec<BatchRow> = Vec::new();
    let mut summary = BatchSummary::default();
    let mut first_line_of: HashMap<String, usize> = HashMap::new();

    for (index, line) in lines.iter().enumerate() {
        let line_number = index + 1;
        if header == Some(index) {
            continue;
        }
        if line.trim().is_empty() {
            summary.blank += 1;
            continue;
        }
        if rows.len() == MAX_ROWS {
            return Err(BatchError::TooManyRows { max: MAX_ROWS });
        }
        let cells = split_cells(line, separator);
        let value = cell_value(cells.get(column).copied().unwrap_or(""));
        let status = match Digits::parse(value) {
            Ok(digits) => match first_line_of.get(digits.as_str()) {
                Some(&first_line) => RowStatus::DuplicateOf { line: first_line },
                None => {
                    first_line_of.insert(digits.as_str().to_owned(), line_number);
                    RowStatus::Valid(digits)
                }
            },
            Err(invalid) => RowStatus::Invalid(invalid),
        };
        match &status {
            RowStatus::Valid(_) => summary.valid += 1,
            RowStatus::Invalid(_) => summary.invalid += 1,
            RowStatus::DuplicateOf { .. } => summary.duplicates += 1,
        }
        rows.push(BatchRow {
            line: line_number,
            raw: (*line).to_owned(),
            status,
        });
    }
    summary.total = rows.len();
    Ok(BatchParse { rows, summary })
}

/// Separator rule: `;` wins when present (Spanish Excel), else `,`, else
/// the line is a single cell.
fn detect_separator(line: &str) -> Option<char> {
    if line.contains(';') {
        Some(';')
    } else if line.contains(',') {
        Some(',')
    } else {
        None
    }
}

fn split_cells(line: &str, separator: Option<char>) -> Vec<&str> {
    match separator {
        Some(separator) => line.split(separator).collect(),
        None => vec![line],
    }
}

/// The value of a cell: outer whitespace trimmed, then one wrapping layer
/// of double quotes removed. The contents are otherwise verbatim.
fn cell_value(cell: &str) -> &str {
    let trimmed = cell.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn is_header_name(cell: &str) -> bool {
    let normalized: String = cell_value(cell)
        .chars()
        .flat_map(char::to_lowercase)
        .map(fold_accent)
        .collect();
    HEADER_NAMES.contains(&normalized.as_str())
}

/// Deliberately small accent folding, enough for `número`/`código` and
/// their neighbours; not a general Unicode normalization.
fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_strs(parse: &BatchParse) -> Vec<&str> {
        parse.valid_values().iter().map(|d| d.as_str()).collect()
    }

    #[test]
    fn mixed_batch_reports_each_row_and_never_fails() {
        // Header, valid, invalid, blank, duplicate, too-long: all in one Ok.
        let text = format!("code\n0123\n04-5\n\n0123\n{}\n", "9".repeat(49));
        let parse = parse_batch(&text).unwrap();
        assert_eq!(
            parse.summary,
            BatchSummary {
                total: 4,
                valid: 1,
                invalid: 2,
                blank: 1,
                duplicates: 1,
            }
        );
        assert_eq!(parse.rows.len(), parse.summary.total);
        assert_eq!(parse.rows[0].line, 2);
        assert_eq!(parse.rows[0].raw, "0123");
        assert_eq!(
            parse.rows[0].status,
            RowStatus::Valid(Digits::parse("0123").unwrap())
        );
        assert_eq!(parse.rows[1].line, 3);
        assert_eq!(
            parse.rows[1].status,
            RowStatus::Invalid(Invalid::Characters)
        );
        assert_eq!(parse.rows[2].line, 5);
        assert_eq!(parse.rows[2].status, RowStatus::DuplicateOf { line: 2 });
        assert_eq!(parse.rows[3].line, 6);
        assert_eq!(parse.rows[3].status, RowStatus::Invalid(Invalid::TooLong));
        assert_eq!(valid_strs(&parse), ["0123"]);
    }

    #[test]
    fn row_limit_is_exact() {
        let at_limit = "0\n".repeat(MAX_ROWS);
        let parse = parse_batch(&at_limit).unwrap();
        assert_eq!(parse.summary.total, MAX_ROWS);
        assert_eq!(parse.summary.valid, 1);
        assert_eq!(parse.summary.duplicates, MAX_ROWS - 1);

        let over_limit = "0\n".repeat(MAX_ROWS + 1);
        assert_eq!(
            parse_batch(&over_limit),
            Err(BatchError::TooManyRows { max: MAX_ROWS })
        );
    }

    #[test]
    fn byte_limit_is_exact() {
        // One huge all-digits line: globally acceptable, row is TooLong.
        let at_limit = "1".repeat(MAX_INPUT_BYTES);
        let parse = parse_batch(&at_limit).unwrap();
        assert_eq!(parse.summary.total, 1);
        assert_eq!(parse.rows[0].status, RowStatus::Invalid(Invalid::TooLong));

        let over_limit = "1".repeat(MAX_INPUT_BYTES + 1);
        assert_eq!(
            parse_batch(&over_limit),
            Err(BatchError::InputTooLarge {
                len: MAX_INPUT_BYTES + 1,
                max: MAX_INPUT_BYTES,
            })
        );
    }

    #[test]
    fn leading_zeros_are_preserved_and_significant() {
        let parse = parse_batch("001\n01\n00000\n001").unwrap();
        assert_eq!(valid_strs(&parse), ["001", "01", "00000"]);
        assert_eq!(parse.summary.duplicates, 1);
        assert_eq!(parse.rows[3].status, RowStatus::DuplicateOf { line: 1 });
    }

    #[test]
    fn semicolon_separator_from_spanish_excel() {
        let parse = parse_batch("0123;etiqueta uno\n0456;etiqueta dos").unwrap();
        assert_eq!(valid_strs(&parse), ["0123", "0456"]);
        assert_eq!(parse.rows[0].raw, "0123;etiqueta uno");
    }

    #[test]
    fn spanish_header_selects_its_column() {
        let parse = parse_batch("Descripción;Número\nfoo;0123\nbar;0456").unwrap();
        assert_eq!(parse.summary.total, 2);
        assert_eq!(parse.rows[0].line, 2);
        assert_eq!(valid_strs(&parse), ["0123", "0456"]);

        let parse = parse_batch("CÓDIGO,nota\n0789,x").unwrap();
        assert_eq!(valid_strs(&parse), ["0789"]);

        // Every recognized name, any case, works as a lone header line.
        for header in ["number", "NUMERO", "Code", "código"] {
            let parse = parse_batch(&format!("{header}\n0123")).unwrap();
            assert_eq!(valid_strs(&parse), ["0123"], "header {header:?}");
        }
    }

    #[test]
    fn duplicate_across_non_contiguous_lines_points_at_first() {
        let parse = parse_batch("0111\n0222\n0333\n0111\n0222").unwrap();
        assert_eq!(parse.summary.duplicates, 2);
        assert_eq!(parse.rows[3].line, 4);
        assert_eq!(parse.rows[3].status, RowStatus::DuplicateOf { line: 1 });
        assert_eq!(parse.rows[4].line, 5);
        assert_eq!(parse.rows[4].status, RowStatus::DuplicateOf { line: 2 });
    }

    #[test]
    fn caller_chooses_whether_duplicates_are_included() {
        let parse = parse_batch("0123\n0456\n0123").unwrap();
        assert_eq!(valid_strs(&parse), ["0123", "0456"]);
        let with_duplicates: Vec<&str> = parse
            .valid_values_including_duplicates()
            .iter()
            .map(|d| d.as_str())
            .collect();
        assert_eq!(with_duplicates, ["0123", "0456", "0123"]);
        // A duplicate entry borrows the very first occurrence's Digits.
        let values = parse.valid_values_including_duplicates();
        assert!(std::ptr::eq(values[0], values[2]));
    }

    #[test]
    fn whitespace_around_the_cell_is_trimmed_but_never_inside() {
        let parse = parse_batch(" 0123 \n01 23\n0456 \t").unwrap();
        assert_eq!(valid_strs(&parse), ["0123", "0456"]);
        assert_eq!(parse.rows[0].raw, " 0123 "); // raw is never trimmed
        assert_eq!(
            parse.rows[1].status,
            RowStatus::Invalid(Invalid::Characters)
        );

        // Same rule when the padded value sits in a selected CSV cell.
        let parse = parse_batch("nota,code\nx, 0123 \ny,01 23").unwrap();
        assert_eq!(valid_strs(&parse), ["0123"]);
        assert_eq!(
            parse.rows[1].status,
            RowStatus::Invalid(Invalid::Characters)
        );
    }

    #[test]
    fn crlf_and_lf_both_split_and_raw_has_no_cr() {
        let parse = parse_batch("0123\r\n0456\n0789\r\n").unwrap();
        assert_eq!(valid_strs(&parse), ["0123", "0456", "0789"]);
        assert_eq!(parse.rows[0].raw, "0123");
        assert_eq!(parse.rows[2].line, 3);
    }

    #[test]
    fn quotes_are_removed_one_layer_and_nothing_more() {
        let parse = parse_batch("\"0123\"").unwrap();
        assert_eq!(valid_strs(&parse), ["0123"]);
        let parse = parse_batch("\"0456\",nota").unwrap();
        assert_eq!(valid_strs(&parse), ["0456"]);

        // Spaces inside quotes are part of the value: not trimmed away.
        let parse = parse_batch("\" 0123 \"").unwrap();
        assert_eq!(
            parse.rows[0].status,
            RowStatus::Invalid(Invalid::Characters)
        );

        // Unsupported, as documented: separator embedded in quotes breaks
        // the cell, and an unbalanced quote is left in place. Both rows
        // are invalid; parsing still succeeds.
        let parse = parse_batch("\"01,23\",x\n\"0456").unwrap();
        assert_eq!(
            parse.rows[0].status,
            RowStatus::Invalid(Invalid::Characters)
        );
        assert_eq!(
            parse.rows[1].status,
            RowStatus::Invalid(Invalid::Characters)
        );

        // Single quotes are not quoting at all.
        let parse = parse_batch("'0123'").unwrap();
        assert_eq!(
            parse.rows[0].status,
            RowStatus::Invalid(Invalid::Characters)
        );
    }

    #[test]
    fn first_column_is_default_and_extra_columns_are_ignored() {
        let parse = parse_batch("0123,foo,bar\n0456,baz").unwrap();
        assert_eq!(valid_strs(&parse), ["0123", "0456"]);
    }

    #[test]
    fn missing_selected_column_is_empty_not_an_error() {
        let parse = parse_batch("nota;code\nsolo-nota\nnota;0123").unwrap();
        assert_eq!(parse.rows[0].status, RowStatus::Invalid(Invalid::Empty));
        assert_eq!(valid_strs(&parse), ["0123"]);
    }

    #[test]
    fn blank_lines_count_apart_and_header_counts_nowhere() {
        let parse = parse_batch("\n  \nnumero\n0123\n\n").unwrap();
        assert_eq!(
            parse.summary,
            BatchSummary {
                total: 1,
                valid: 1,
                invalid: 0,
                blank: 3,
                duplicates: 0,
            }
        );
        assert_eq!(parse.rows[0].line, 4);

        // A separator-only line is a data row with an empty value cell.
        let parse = parse_batch("0123;x\n;").unwrap();
        assert_eq!(parse.rows[1].status, RowStatus::Invalid(Invalid::Empty));
    }

    #[test]
    fn invalid_rows_are_never_duplicates() {
        let parse = parse_batch("ab\nab").unwrap();
        assert_eq!(parse.summary.invalid, 2);
        assert_eq!(parse.summary.duplicates, 0);
    }

    #[test]
    fn empty_and_header_only_inputs_are_empty_batches() {
        for text in ["", "\n\n", "codigo\n"] {
            let parse = parse_batch(text).unwrap();
            assert_eq!(parse.summary.total, 0, "input {text:?}");
            assert!(parse.valid_values().is_empty());
        }
    }
}
