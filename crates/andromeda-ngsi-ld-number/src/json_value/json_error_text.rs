//! The text of a JSON reader's or writer's error, as a client or an operator
//! reads it.
//!
//! sonic-rs spells an error over several lines: its message, the position,
//! and a snippet of about sixteen characters of the input around the fault
//! with a caret line below it. A problem detail or a log line carries one
//! line of lowercase prose and never quotes the input back, so the message is
//! cut at its first line break, its first letter lowercased unless the first
//! word is an acronym (`EOF while parsing` stays as it is), and the position
//! kept or dropped as the reader of the text needs it.
//!
//! One message is written in the broker's own terms: sonic-rs words the
//! refusal of a nesting too deep after its own limit, while the token reader
//! raises the same refusal at the broker's
//! [`JSON_NESTING_LIMIT`], which a client is told instead.

use crate::json_value::JSON_NESTING_LIMIT;
use sonic_rs::error::ErrorCode;
use std::fmt::{self, Write};

/// Whether the position sonic-rs gives is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    /// ` at line L column C` follows the message, when sonic-rs gives one.
    Shown,
    /// The message alone.
    Omitted,
}

/// The one-line text of a `sonic_rs::Error`.
#[derive(Clone, Copy, Debug)]
pub struct JsonErrorText<'e> {
    /// The error spelled.
    error: &'e sonic_rs::Error,
    /// Whether its position is written.
    position: Position,
}

impl<'e> JsonErrorText<'e> {
    /// The message of `error` followed by its position, when it has one.
    #[must_use]
    pub const fn new(error: &'e sonic_rs::Error) -> JsonErrorText<'e> {
        JsonErrorText {
            error,
            position: Position::Shown,
        }
    }

    /// The message of `error` alone.
    #[must_use]
    pub const fn without_position(error: &'e sonic_rs::Error) -> JsonErrorText<'e> {
        JsonErrorText {
            error,
            position: Position::Omitted,
        }
    }
}

impl fmt::Display for JsonErrorText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first_line = FirstLine::default();
        // Writing into the cut never fails: it stops taking text at the first
        // line break instead.
        write!(first_line, "{}", self.error)?;
        let line = first_line.text.as_str();
        let Some(message) = without_position(line, self.error) else {
            return write_message(formatter, line);
        };
        write_message(formatter, message)?;
        match self.position {
            Position::Shown => write!(formatter, " at line {} column {}", self.error.line(), self.error.column()),
            Position::Omitted => Ok(()),
        }
    }
}

/// The message `line`, the first line of `error`'s text, carries before the
/// ` at line L column C` sonic-rs appends when it gives a position; `None`
/// when it gives none.
fn without_position<'l>(line: &'l str, error: &sonic_rs::Error) -> Option<&'l str> {
    if error.line() == 0 {
        return None;
    }
    let (message, position) = line.rsplit_once(" at line ")?;
    let (line_number, column) = position.split_once(" column ")?;
    (line_number.parse() == Ok(error.line()) && column.parse() == Ok(error.column())).then_some(message)
}

/// Write `message`, the first line of a sonic-rs message without its
/// position: the refusal of a nesting too deep in the broker's terms, any
/// other message with its first letter lowercased unless the first word is a
/// name written with capitals inside it (`EOF`, `GeoJSON`).
fn write_message(formatter: &mut fmt::Formatter<'_>, message: &str) -> fmt::Result {
    if is_nesting_refusal(message) {
        return formatter.write_fmt(format_args!("nesting deeper than {JSON_NESTING_LIMIT} arrays and objects"));
    }
    let mut characters = message.chars();
    let Some(first) = characters.next() else {
        return Ok(());
    };
    let rest = characters.as_str();
    let first_word_rest = rest.split(char::is_whitespace).next().unwrap_or_default();
    if first_word_rest.chars().any(char::is_uppercase) {
        formatter.write_str(message)
    } else {
        formatter.write_fmt(format_args!("{}{rest}", first.to_lowercase()))
    }
}

/// Whether `message` is sonic-rs's refusal of a nesting too deep, which names
/// sonic-rs's own limit rather than the one the token reader refuses at.
///
/// sonic-rs exposes no error's code, only the message each code is written
/// with, so the refusal is told by that message, taken from sonic-rs itself.
fn is_nesting_refusal(message: &str) -> bool {
    message == ErrorCode::RecursionLimitExceeded.to_string()
}

/// The text written up to its first line break.
#[derive(Default)]
struct FirstLine {
    /// The text kept.
    text: String,
    /// Whether a line break was met, after which nothing is kept.
    ended: bool,
}

impl Write for FirstLine {
    fn write_str(&mut self, piece: &str) -> fmt::Result {
        if self.ended {
            return Ok(());
        }
        match piece.split_once('\n') {
            Some((before, _)) => {
                self.text.push_str(before);
                self.ended = true;
            }
            None => self.text.push_str(piece),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::json_value::{JSON_NESTING_LIMIT, json_error_text::JsonErrorText, json_tokens::JsonTokens};
    use serde::de::Error;
    use sonic_rs::error::ErrorCode;

    /// The refusal the token reader raises for a text nesting one container
    /// past the broker's limit.
    fn nesting_refusal() -> sonic_rs::Error {
        let text = "[".repeat(JSON_NESTING_LIMIT + 1);
        let mut tokens = JsonTokens::new(text.as_bytes());
        loop {
            match tokens.next_token() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("the text was read past the limit"),
                Err(refusal) => return refusal,
            }
        }
    }

    /// sonic-rs 0.5.12 words the refusal after its own limit of 128; the text
    /// is pinned so a sonic-rs that words it otherwise is looked at again
    /// rather than passed on.
    #[test]
    fn sonic_rs_words_the_nesting_refusal_after_its_own_limit() {
        pretty_assertions::assert_eq!(
            ErrorCode::RecursionLimitExceeded.to_string(),
            "Encountered nesting of JSON maps and arrays more than 128 layers deep"
        );
        let refusal = nesting_refusal();
        let first_line = refusal.to_string().lines().next().map(str::to_owned);
        pretty_assertions::assert_eq!(
            first_line.as_deref(),
            Some("Encountered nesting of JSON maps and arrays more than 128 layers deep at line 1 column 128")
        );
    }

    /// A text nesting exactly one container past the limit is told the limit
    /// it passed, in the broker's terms.
    #[test]
    fn the_nesting_refusal_names_the_broker_limit() {
        let refusal = nesting_refusal();
        assert!(refusal.is_syntax());
        pretty_assertions::assert_eq!(
            JsonErrorText::new(&refusal).to_string(),
            "nesting deeper than 127 arrays and objects at line 1 column 128"
        );
        pretty_assertions::assert_eq!(
            JsonErrorText::without_position(&refusal).to_string(),
            "nesting deeper than 127 arrays and objects"
        );
    }

    #[test]
    fn a_syntax_error_is_one_lowercase_line_with_its_position() {
        let error = sonic_rs::from_str::<Vec<u8>>("[1,tru]").expect_err("no literal");
        pretty_assertions::assert_eq!(
            JsonErrorText::new(&error).to_string(),
            "invalid literal (`true`, `false`, or a `null`) while parsing at line 1 column 7"
        );
        pretty_assertions::assert_eq!(
            JsonErrorText::without_position(&error).to_string(),
            "invalid literal (`true`, `false`, or a `null`) while parsing"
        );
    }

    #[test]
    fn an_acronym_opening_the_message_keeps_its_capitals() {
        let error = sonic_rs::from_str::<Vec<u8>>("[1,").expect_err("truncated");
        pretty_assertions::assert_eq!(JsonErrorText::new(&error).to_string(), "EOF while parsing at line 1 column 3");
    }

    #[test]
    fn a_name_with_capitals_inside_opening_the_message_keeps_its_capitals() {
        let error = <sonic_rs::Error as Error>::custom("GeoJSON position has a non-numeric ordinate");
        pretty_assertions::assert_eq!(
            JsonErrorText::without_position(&error).to_string(),
            "GeoJSON position has a non-numeric ordinate"
        );
    }

    #[test]
    fn a_message_of_the_reader_s_visitor_keeps_its_text_and_drops_the_snippet() {
        let error = sonic_rs::from_str::<u16>("\n  \"x\"").expect_err("a string is no number");
        let text = JsonErrorText::new(&error).to_string();
        assert!(!text.contains('\n'), "{text}");
        assert!(text.starts_with("invalid type: string \"x\", expected u16 at line 2 column"), "{text}");
        pretty_assertions::assert_eq!(JsonErrorText::without_position(&error).to_string(), "invalid type: string \"x\", expected u16");
    }

    #[test]
    fn an_error_without_a_position_is_its_message() {
        let error = sonic_rs::Error::custom("the member 'id' is missing");
        pretty_assertions::assert_eq!(JsonErrorText::new(&error).to_string(), "the member 'id' is missing");
        pretty_assertions::assert_eq!(JsonErrorText::without_position(&error).to_string(), "the member 'id' is missing");
    }

    #[test]
    fn a_message_ending_like_a_position_is_cut_only_at_the_real_position() {
        let error = sonic_rs::from_str::<u16>(r#""at line 9 column 9""#).expect_err("a string is no number");
        pretty_assertions::assert_eq!(
            JsonErrorText::without_position(&error).to_string(),
            "invalid type: string \"at line 9 column 9\", expected u16"
        );
    }
}
