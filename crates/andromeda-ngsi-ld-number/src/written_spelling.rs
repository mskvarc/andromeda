//! The JSON spelling a [`JsonNumber`] is written with, and the rendering it
//! displays as.
//!
//! A number displays as the arbitrary-precision decimal's formatter renders
//! it, and is written as that rendering with an exponent marker lowercase and
//! its sign always spelled (`1E-7` is `1e-7`, `1E+400` and `1E400` are
//! `1e+400`), so every written exponent reads alike. The decimal renders
//! through text of its own: its digits as a string, then the rendering as
//! another. A number whose digits fit a machine word and whose rendering
//! carries no exponent, which covers the numbers of real-world Property
//! values, is rendered the same way in a buffer on the stack instead, so
//! displaying or writing it allocates nothing.

use crate::{
    JsonNumber,
    number_token::{PLAIN_LEADING_ZEROS, PLAIN_TRAILING_ZEROS},
};
use bigdecimal::{BigDecimal, ToPrimitive, Zero, num_bigint::Sign};
use std::{borrow::Cow, fmt, str};

/// The most decimal digits a `u64` has.
const WORD_DIGITS: usize = 20;

/// The most bytes a plain integer takes: a sign, then a word's digits and
/// the trailing zeros an integer is written with in full.
const PLAIN_INTEGER_BYTES: usize = 1 + WORD_DIGITS + PLAIN_TRAILING_ZEROS;

/// The most bytes a plain value below one takes: a sign, `0.`, the leading
/// zeros written in full, then a word's digits.
const PLAIN_FRACTION_BYTES: usize = 1 + 2 + PLAIN_LEADING_ZEROS + WORD_DIGITS;

/// The most bytes a plain spelling takes, whichever of its forms it has.
const PLAIN_SPELLING_BYTES: usize = if PLAIN_INTEGER_BYTES > PLAIN_FRACTION_BYTES {
    PLAIN_INTEGER_BYTES
} else {
    PLAIN_FRACTION_BYTES
};

impl JsonNumber {
    /// Hand `write` the JSON spelling the number is written with: its
    /// canonical rendering, any exponent marker lowercase and its sign
    /// spelled.
    pub fn with_written_spelling<R>(&self, write: impl FnOnce(&str) -> R) -> R {
        let plain = PlainSpelling::of(self.decimal());
        match plain.as_ref().and_then(PlainSpelling::text) {
            Some(text) => write(text),
            None => write(&written_exponent(&self.to_string())),
        }
    }
}

// Hand-written: a plain rendering is written from the stack and any other
// is left to the decimal's formatter, which no derive expresses. Both go
// through the formatter's integral padding, as the decimal's own rendering
// does, and a precision is left to the decimal, which rounds to it.
impl fmt::Display for JsonNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let plain = formatter.precision().is_none().then(|| PlainSpelling::of(self.decimal())).flatten();
        match plain.as_ref().and_then(PlainSpelling::text) {
            Some(text) => match text.strip_prefix('-') {
                Some(digits) => formatter.pad_integral(false, "", digits),
                None => formatter.pad_integral(true, "", text),
            },
            None => fmt::Display::fmt(self.decimal(), formatter),
        }
    }
}

/// The rendering `rendered` of a [`JsonNumber`] as the number is written in
/// JSON: an exponent marker lowercase and its sign always spelled, so every
/// written exponent reads alike; a rendering without an exponent is written
/// as it is.
fn written_exponent(rendered: &str) -> Cow<'_, str> {
    let Some((mantissa, exponent)) = rendered.split_once(['e', 'E']) else {
        return Cow::Borrowed(rendered);
    };
    let sign = if exponent.starts_with(['+', '-']) { "" } else { "+" };
    Cow::Owned(format!("{mantissa}e{sign}{exponent}"))
}

/// The rendering of a decimal with no exponent, written on the stack.
struct PlainSpelling {
    /// The bytes written, from the first.
    bytes: [u8; PLAIN_SPELLING_BYTES],
    /// How many bytes are written.
    len: usize,
}

impl PlainSpelling {
    /// The rendering of `decimal`, when its digits fit a `u64` and the
    /// decimal renders without an exponent: an integer with at most
    /// [`PLAIN_TRAILING_ZEROS`] zeros past its digits, or a value below one
    /// with at most [`PLAIN_LEADING_ZEROS`] zeros between the point and its
    /// first digit, as the decimal's own formatter decides. A zero renders as
    /// `0` whatever its scale, as that formatter renders it. `None` also for
    /// a spelling the buffer has no room for, which the formatter writes.
    fn of(decimal: &BigDecimal) -> Option<PlainSpelling> {
        let (int_val, scale) = decimal.as_bigint_and_scale();
        let digits = WordDigits::of(int_val.magnitude().to_u64()?);
        let mut spelling = PlainSpelling {
            bytes: [0; PLAIN_SPELLING_BYTES],
            len: 0,
        };
        if int_val.is_zero() {
            spelling.push(b"0")?;
            return Some(spelling);
        }
        if int_val.sign() == Sign::Minus {
            spelling.push(b"-")?;
        }
        let written = digits.written();
        if scale <= 0 {
            let zeros = usize::try_from(scale.unsigned_abs()).ok().filter(|zeros| *zeros <= PLAIN_TRAILING_ZEROS)?;
            spelling.push(written)?;
            spelling.push_zeros(zeros)?;
            return Some(spelling);
        }
        let fraction = usize::try_from(scale).ok()?;
        if let Some(integer) = written.len().checked_sub(fraction).filter(|integer| *integer > 0) {
            let (whole, part) = written.split_at(integer);
            spelling.push(whole)?;
            spelling.push(b".")?;
            spelling.push(part)?;
        } else {
            let zeros = fraction.checked_sub(written.len()).filter(|zeros| *zeros <= PLAIN_LEADING_ZEROS)?;
            spelling.push(b"0.")?;
            spelling.push_zeros(zeros)?;
            spelling.push(written)?;
        }
        Some(spelling)
    }

    /// Write `bytes` next; `None` when the buffer has no room for them.
    fn push(&mut self, bytes: &[u8]) -> Option<()> {
        let room = self.bytes.get_mut(self.len..self.len.checked_add(bytes.len())?)?;
        room.copy_from_slice(bytes);
        self.len += bytes.len();
        Some(())
    }

    /// Write `count` zeros next; `None` when the buffer has no room for them.
    fn push_zeros(&mut self, count: usize) -> Option<()> {
        let room = self.bytes.get_mut(self.len..self.len.checked_add(count)?)?;
        room.fill(b'0');
        self.len += count;
        Some(())
    }

    /// The text written; `None` would mean it is no UTF-8, which ASCII digits
    /// always are.
    fn text(&self) -> Option<&str> {
        self.bytes.get(..self.len).and_then(|written| str::from_utf8(written).ok())
    }
}

/// The decimal digits of a `u64`, most significant first.
struct WordDigits {
    /// The digits, right-aligned.
    bytes: [u8; WORD_DIGITS],
    /// Where the first digit stands.
    start: usize,
}

impl WordDigits {
    /// The digits of `value`; `0` for zero.
    fn of(mut value: u64) -> WordDigits {
        let mut digits = WordDigits {
            bytes: [b'0'; WORD_DIGITS],
            start: WORD_DIGITS,
        };
        loop {
            digits.start -= 1;
            if let (Some(slot), Ok(digit)) = (digits.bytes.get_mut(digits.start), u8::try_from(value % 10)) {
                *slot = b'0' + digit;
            }
            value /= 10;
            if value == 0 || digits.start == 0 {
                return digits;
            }
        }
    }

    /// The digits written.
    fn written(&self) -> &[u8] {
        self.bytes.get(self.start..).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        JsonNumber,
        written_spelling::{PlainSpelling, written_exponent},
    };
    use bigdecimal::{BigDecimal, num_bigint::BigInt};
    use std::str::FromStr;

    /// The spelling the decimal's own formatter gives `number`, with its
    /// exponent written as JSON writes it.
    fn rendered(number: &JsonNumber) -> String {
        written_exponent(&number.decimal().to_string()).into_owned()
    }

    /// Every decimal of a word's digits, at every scale around the plain
    /// range and in both signs, normalised or not, is spelled on the stack
    /// exactly as the decimal's formatter renders it, or left to that
    /// formatter.
    #[test]
    fn a_plain_spelling_is_the_rendering_of_the_decimal_formatter() {
        let mantissas: [u64; 18] = [
            0,
            1,
            5,
            9,
            10,
            12,
            99,
            100,
            123_456_789,
            1_000_000,
            1_200,
            u64::from(u32::MAX),
            1 << 53,
            10_000_000_000_000_000_000,
            9_999_999_999_999_999_999,
            u64::MAX - 1,
            u64::MAX,
            500_000_000_000_000_000,
        ];
        let mut planned = 0;
        for mantissa in mantissas {
            for scale in -25_i64..=30 {
                for signed in [BigInt::from(mantissa), -BigInt::from(mantissa)] {
                    let number = JsonNumber(BigDecimal::new(signed, scale));
                    let plain = PlainSpelling::of(number.decimal());
                    if let Some(text) = plain.as_ref().and_then(PlainSpelling::text) {
                        planned += 1;
                        pretty_assertions::assert_eq!(text, rendered(&number), "{mantissa} at scale {scale}");
                    }
                    pretty_assertions::assert_eq!(number.with_written_spelling(str::to_owned), rendered(&number), "{mantissa} at scale {scale}");
                }
            }
        }
        assert!(planned > 1_000, "{planned}");
    }

    /// Past fifteen zeros after an integer's digits, or five zeros between
    /// the point and the first digit, the decimal's formatter writes an
    /// exponent, and the number is left to it.
    #[test]
    fn a_number_past_the_plain_range_is_left_to_the_decimal_formatter() {
        for (token, written) in [
            ("1000000000000000", "1000000000000000"),
            ("10000000000000000", "1e+16"),
            ("0.000001", "0.000001"),
            ("0.0000001", "1e-7"),
            ("18446744073709551616", "18446744073709551616"),
            ("-2.5e-400", "-2.5e-400"),
            ("15E+299", "15e+299"),
        ] {
            let number = JsonNumber::from_str(token).expect("a number");
            pretty_assertions::assert_eq!(number.with_written_spelling(str::to_owned), written, "{token}");
        }
        assert!(PlainSpelling::of(JsonNumber::from_str("18446744073709551616").expect("a number").decimal()).is_none());
    }

    /// A number displays as its decimal does under every formatter flag:
    /// width, fill and alignment, a forced sign, zero padding and a precision.
    #[test]
    fn a_number_displays_as_its_decimal_under_every_flag() {
        for token in [
            "0",
            "7",
            "-7",
            "21.5",
            "-0.05",
            "100",
            "1200.25",
            "18446744073709551615",
            "1e-7",
            "-15E+299",
            "0.000001",
        ] {
            let number = JsonNumber::from_str(token).expect("a number");
            let decimal = number.decimal();
            let shown = [
                format!("{number}"),
                format!("{number:>12}"),
                format!("{number:*<12}"),
                format!("{number:^11}"),
                format!("{number:+}"),
                format!("{number:08}"),
                format!("{number:.2}"),
                format!("{number:+010.1}"),
            ];
            let expected = [
                format!("{decimal}"),
                format!("{decimal:>12}"),
                format!("{decimal:*<12}"),
                format!("{decimal:^11}"),
                format!("{decimal:+}"),
                format!("{decimal:08}"),
                format!("{decimal:.2}"),
                format!("{decimal:+010.1}"),
            ];
            pretty_assertions::assert_eq!(shown, expected, "{token}");
        }
    }

    #[test]
    fn a_written_exponent_is_lowercase_and_signed() {
        for (rendered, written) in [
            ("1E-7", "1e-7"),
            ("1E+400", "1e+400"),
            ("15E299", "15e+299"),
            ("1.5", "1.5"),
            ("-2.5E-400", "-2.5e-400"),
        ] {
            pretty_assertions::assert_eq!(written_exponent(rendered), written, "{rendered}");
        }
    }
}
