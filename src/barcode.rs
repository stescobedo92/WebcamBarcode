use crate::number::Digits;

const QUIET: usize = 12;
const START_B: usize = 104;
const START_C: usize = 105;
const TO_B: usize = 100;
const STOP: usize = 106;

// ISO/IEC 15417. Alternating widths starting with black, indexed by symbol
// value. The stop symbol has an extra two-module termination bar.
#[rustfmt::skip]
pub(crate) const WIDTHS: [&str; 107] = [
    "212222","222122","222221","121223","121322","131222","122213","122312","132212","221213",
    "221312","231212","112232","122132","122231","113222","123122","123221","223211","221132",
    "221231","213212","223112","312131","311222","321122","321221","312212","322112","322211",
    "212123","212321","232121","111323","131123","131321","112313","132113","132311","211313",
    "231113","231311","112133","112331","132131","113123","113321","133121","313121","211331",
    "231131","213113","213311","213131","311123","311321","331121","312113","312311","332111",
    "314111","221411","431111","111224","111422","121124","121421","141122","141221","112214",
    "112412","122114","122411","142112","142211","241211","221114","413111","241112","134111",
    "111242","121142","121241","114212","124112","124211","411212","421112","421211","212141",
    "214121","412121","111143","111341","131141","114113","114311","411113","411311","113141",
    "114131","311141","411131","211412","211214","211232","2331112",
];

fn symbols(number: &Digits) -> Vec<usize> {
    let (pairs, tail) = number.as_str().as_bytes().as_chunks::<2>();
    let mut codes = Vec::with_capacity(pairs.len() + 5);
    if pairs.is_empty() {
        codes.push(START_B);
    } else {
        codes.push(START_C);
        for pair in pairs {
            codes.push(usize::from(10 * (pair[0] - b'0') + pair[1] - b'0'));
        }
    }
    if let [digit] = tail {
        if codes[0] == START_C {
            codes.push(TO_B);
        }
        codes.push(usize::from(digit - b' '));
    }
    let checksum = codes
        .iter()
        .enumerate()
        .map(|(i, n)| i.max(1) * n)
        .sum::<usize>()
        % 103;
    codes.extend([checksum, STOP]);
    codes
}

pub struct Barcode {
    pub number: Digits,
    modules: Vec<bool>,
}

impl Barcode {
    pub fn new(number: Digits) -> Self {
        let codes = symbols(&number);
        let mut modules = Vec::with_capacity(2 * QUIET + codes.len() * 11 + 2);
        modules.resize(QUIET, false);
        for code in codes {
            for (index, width) in WIDTHS[code].bytes().enumerate() {
                modules.extend(std::iter::repeat_n(
                    index % 2 == 0,
                    usize::from(width - b'0'),
                ));
            }
        }
        modules.resize(modules.len() + QUIET, false);
        Self { number, modules }
    }

    /// Full module row including both quiet zones. `true` is a black module.
    pub fn modules(&self) -> &[bool] {
        &self.modules
    }

    /// Center whole modules. Never resample or clip bars to fit.
    pub fn bars(&self, available: i32) -> Option<impl Iterator<Item = (i32, i32)> + '_> {
        let count = self.modules.len() as i32;
        let unit = (available / count).min(8);
        if unit < 2 {
            return None;
        }
        let mut x = (available - count * unit) / 2;
        Some(self.modules.chunk_by(|a, b| a == b).filter_map(move |run| {
            let left = x;
            x += run.len() as i32 * unit;
            run[0].then_some((left, x))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::number::MAX_DIGITS;

    #[test]
    fn known_vectors_even_odd_and_single_digit() {
        for (text, expected) in [
            ("0", &[104, 16, 17, 106][..]),
            ("001234", &[105, 0, 12, 34, 25, 106]),
            ("007", &[105, 0, 100, 23, 65, 106]),
            ("123456", &[105, 12, 34, 56, 44, 106]),
        ] {
            assert_eq!(symbols(&Digits::parse(text).unwrap()), expected, "{text}");
        }
    }

    #[test]
    fn known_pattern_for_zero_zero() {
        let code = Barcode::new(Digits::parse("00").unwrap());
        let actual: String = code
            .modules
            .iter()
            .map(|&black| if black { '1' } else { '0' })
            .collect();
        assert_eq!(
            actual,
            concat!(
                "000000000000",
                "11010011100",
                "11011001100",
                "11001100110",
                "1100011101011",
                "000000000000"
            )
        );
    }

    #[test]
    fn every_size_has_integer_modules_and_blank_margins() {
        for len in 1..=MAX_DIGITS {
            let code = Barcode::new(Digits::parse(&"0".repeat(len)).unwrap());
            let width = code.modules.len() as i32;
            assert!(code.bars(width * 2 - 1).is_none());
            let bars: Vec<_> = code.bars(width * 3 + 1).unwrap().collect();
            assert_eq!(bars.first().unwrap().0, 36);
            assert_eq!(bars.last().unwrap().1, width * 3 - 36);
            assert!(bars.iter().all(|&(a, b)| a < b && a % 3 == 0 && b % 3 == 0));
        }
    }

    #[test]
    fn reference_symbol_geometry() {
        for (i, pattern) in WIDTHS.iter().enumerate() {
            assert!(!WIDTHS[..i].contains(pattern));
            assert!(pattern.bytes().all(|b| (b'1'..=b'4').contains(&b)));
            assert_eq!(
                pattern.bytes().map(|b| b - b'0').sum::<u8>(),
                if i == STOP { 13 } else { 11 }
            );
        }
    }
}
