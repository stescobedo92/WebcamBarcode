pub const MAX_DIGITS: usize = 48;

/// The only type the encoder accepts. No trimming, normalization or numeric parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Digits(String);

#[derive(Debug, PartialEq, Eq)]
pub enum Invalid {
    Empty,
    Characters,
    TooLong,
}

impl Digits {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if text.is_empty() {
            Err(Invalid::Empty)
        } else if !text.bytes().all(|byte| byte.is_ascii_digit()) {
            Err(Invalid::Characters)
        } else if text.len() > MAX_DIGITS {
            Err(Invalid::TooLong)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_including_leading_zeros_and_large_values() {
        for value in ["0", "00000", "007", &"9".repeat(MAX_DIGITS)] {
            assert_eq!(Digits::parse(value).unwrap().as_str(), value);
        }
        assert_eq!(Digits::parse(""), Err(Invalid::Empty));
        assert_eq!(
            Digits::parse(&"0".repeat(MAX_DIGITS + 1)),
            Err(Invalid::TooLong)
        );
    }

    #[test]
    fn never_silently_repair_or_extract_a_substring() {
        for text in [
            " 01",
            "01 ",
            "04-5",
            "1.2",
            "12\r\n34",
            "7\0",
            "O01",
            "+5",
            "１２３",
            "٥",
            "2\u{202e}9",
        ] {
            assert_eq!(Digits::parse(text), Err(Invalid::Characters), "{text:?}");
        }
    }
}
