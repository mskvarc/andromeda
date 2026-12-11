//! The compact JSON spelling, held to a budget of the bytes it writes.
//!
//! A body is serialised into memory only while it stays small; the budget is
//! what tells the serialiser it has stopped being small. The formatter counts
//! what each value adds and fails the serialisation once the count passes the
//! budget. The count is read from the values, not from the buffer, and each
//! value pays for the punctuation around it: a string counts at its unescaped
//! length, a number at its longest spelling and a raw value at its text, each
//! with 4 bytes more for quotes, the `,` before it and the `:` after a key;
//! `null` and the booleans count the same 4 more, and a container counts at
//! its two brackets and the `,` before it. Every byte written is counted
//! except the escapes inside a string, and an escape writes at most six bytes
//! for one, so the formatter has written at most six times its budget when it
//! refuses. It writes exactly what [`CompactFormatter`] writes.

use sonic_rs::{
    format::{CompactFormatter, Formatter},
    writer::WriteExt,
};
use std::io::{Error as IoError, ErrorKind, Result as IoResult, Write};

/// The punctuation a scalar pays for besides its own spelling: two quotes
/// (its own as a string, those of a number written as a key), the `,` before
/// it and the `:` after it as a key.
const SCALAR_PUNCTUATION: usize = 4;

/// The bytes of `null`.
const NULL: usize = 4;

/// The bytes of `false`, the longer of the two booleans.
const BOOLEAN: usize = 5;

/// The punctuation a container pays for: its opening and closing brackets and
/// the `,` before it.
const CONTAINER_PUNCTUATION: usize = 3;

/// Overrides each listed number method of [`Formatter`] with one that spends
/// the longest spelling of its type and [`SCALAR_PUNCTUATION`] from the
/// budget, then writes the number as [`CompactFormatter`] does.
///
/// Expands to trait methods, so it is invoked inside the `Formatter` impl:
/// `counted_numbers! { write_i64(i64) => 20; }` adds a `write_i64` that spends
/// 24 bytes.
macro_rules! counted_numbers {
    ($($method:ident($number:ty) => $longest:expr;)*) => {
        $(
            #[inline]
            fn $method<W: ?Sized + Write>(&mut self, writer: &mut W, value: $number) -> IoResult<()> {
                self.spend($longest + SCALAR_PUNCTUATION)?;
                CompactFormatter.$method(writer, value)
            }
        )*
    };
}

/// A [`CompactFormatter`] that fails once the bytes it has written pass a
/// budget.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BudgetFormatter {
    /// The bytes still to spend before the formatter refuses.
    left: usize,
}

impl BudgetFormatter {
    /// A formatter that refuses once it has written more than `budget` bytes.
    pub(crate) const fn new(budget: usize) -> BudgetFormatter {
        BudgetFormatter { left: budget }
    }

    /// Take `bytes` from the budget.
    ///
    /// # Errors
    ///
    /// Returns an I/O error of kind [`ErrorKind::FileTooLarge`] when fewer than
    /// `bytes` bytes are left.
    fn spend(&mut self, bytes: usize) -> IoResult<()> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| IoError::from(ErrorKind::FileTooLarge))?;
        Ok(())
    }
}

impl Formatter for BudgetFormatter {
    counted_numbers! {
        write_i8(i8) => 4;
        write_i16(i16) => 6;
        write_i32(i32) => 11;
        write_i64(i64) => 20;
        write_i128(i128) => 40;
        write_u8(u8) => 3;
        write_u16(u16) => 5;
        write_u32(u32) => 10;
        write_u64(u64) => 20;
        write_u128(u128) => 39;
        write_f32(f32) => 15;
        write_f64(f64) => 24;
    }

    #[inline]
    fn begin_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> IoResult<()> {
        self.spend(CONTAINER_PUNCTUATION)?;
        CompactFormatter.begin_array(writer)
    }

    #[inline]
    fn begin_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> IoResult<()> {
        self.spend(CONTAINER_PUNCTUATION)?;
        CompactFormatter.begin_object(writer)
    }

    #[inline]
    fn write_null<W: ?Sized + Write>(&mut self, writer: &mut W) -> IoResult<()> {
        self.spend(NULL + SCALAR_PUNCTUATION)?;
        CompactFormatter.write_null(writer)
    }

    #[inline]
    fn write_bool<W: ?Sized + Write>(&mut self, writer: &mut W, value: bool) -> IoResult<()> {
        self.spend(BOOLEAN + SCALAR_PUNCTUATION)?;
        CompactFormatter.write_bool(writer, value)
    }

    #[inline]
    fn write_number_str<W: ?Sized + Write>(&mut self, writer: &mut W, value: &str) -> IoResult<()> {
        self.spend(value.len().saturating_add(SCALAR_PUNCTUATION))?;
        CompactFormatter.write_number_str(writer, value)
    }

    #[inline]
    fn write_string_fast<W: ?Sized + WriteExt>(&mut self, writer: &mut W, value: &str, need_quote: bool) -> IoResult<()> {
        self.spend(value.len().saturating_add(SCALAR_PUNCTUATION))?;
        CompactFormatter.write_string_fast(writer, value, need_quote)
    }

    #[inline]
    fn write_raw_value<W: ?Sized + Write>(&mut self, writer: &mut W, raw: &str) -> IoResult<()> {
        self.spend(raw.len().saturating_add(SCALAR_PUNCTUATION))?;
        CompactFormatter.write_raw_value(writer, raw)
    }
}

#[cfg(test)]
mod tests {
    use crate::budget_formatter::BudgetFormatter;
    use serde::Serialize;
    use sonic_rs::Serializer;
    use std::io::ErrorKind;

    /// A body of every kind of value the formatter counts.
    #[derive(Serialize)]
    struct Mixed {
        text: &'static str,
        whole: i64,
        unsigned: u8,
        fraction: f64,
        flag: bool,
        nothing: Option<u8>,
        list: [u32; 3],
    }

    const MIXED: Mixed = Mixed {
        text: "tab\t \"quoted\" é",
        whole: -42,
        unsigned: 7,
        fraction: 0.25,
        flag: true,
        nothing: None,
        list: [1, 22, 333],
    };

    fn formatted<T: Serialize + ?Sized>(value: &T, budget: usize) -> Result<Vec<u8>, sonic_rs::Error> {
        let mut buffer = Vec::new();
        value.serialize(&mut Serializer::with_formatter(&mut buffer, BudgetFormatter::new(budget)))?;
        Ok(buffer)
    }

    #[test]
    fn a_value_within_the_budget_is_written_as_the_compact_formatter_writes_it() {
        pretty_assertions::assert_eq!(
            formatted(&MIXED, usize::MAX).expect("an unlimited budget"),
            sonic_rs::to_vec(&MIXED).expect("the compact spelling")
        );
    }

    /// The object counts 3; its keys 4 + 5 + 8 + 8 + 4 + 7 + 4 = 40 bytes of
    /// text and 7 times 4; its values 16 bytes of text, 20, 3, 24, 5 and 4,
    /// each with 4 more, and the list 3 and 3 times 10 + 4: 3 + 68 + 141 = 212
    /// bytes in all.
    #[test]
    fn the_budget_holds_exactly_the_counted_bytes() {
        formatted(&MIXED, 212).expect("212 bytes are the whole count");
        let refused = formatted(&MIXED, 211).expect_err("211 bytes are one short");
        pretty_assertions::assert_eq!(refused.io_error_kind(), Some(ErrorKind::FileTooLarge));
    }

    /// 100 empty arrays in one count 101 times 3, 303 bytes, for the 301 bytes
    /// they write: 2 + 100 times 2 brackets and 99 commas.
    #[test]
    fn punctuation_alone_spends_the_budget() {
        let empties = vec![Vec::<u8>::new(); 100];
        pretty_assertions::assert_eq!(formatted(&empties, 303).expect("303 bytes are the whole count").len(), 301);
        assert!(formatted(&empties, 302).is_err(), "303 bytes pass 302");
    }

    #[test]
    fn a_string_past_the_budget_is_refused_before_it_is_written() {
        let refused = formatted("abcdefgh", 11).expect_err("eight characters and their punctuation pass eleven bytes");
        assert!(refused.is_io(), "the refusal is the formatter's: {refused:?}");
    }

    #[test]
    fn a_raw_value_counts_at_its_text_and_its_punctuation() {
        let raw: sonic_rs::LazyValue<'_> = sonic_rs::from_str("[1,2,3]").expect("a JSON array");
        pretty_assertions::assert_eq!(formatted(&raw, 11).expect("seven bytes of text and four of punctuation"), b"[1,2,3]");
        assert!(formatted(&raw, 10).is_err(), "eleven bytes pass ten");
    }
}
