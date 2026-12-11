//! Where the canonical text of a JSON value is written.
//!
//! A literal's canonical text is often the very text it was admitted from: a
//! string, a number already in its canonical spelling, a value written
//! without whitespace. Such a text is not copied into a text of its own while
//! it is written: [`RewrittenText`] keeps it as a slice of the text read
//! until the first byte that differs, and only then copies what it has
//! matched so far and writes on.

use std::{
    borrow::Cow,
    fmt::{self, Display, Write},
};

/// A text a canonical text is written into.
pub(crate) trait CanonicalSink {
    /// Write `text` next.
    fn push_str(&mut self, text: &str);

    /// Write the text `value` displays as next, without building it apart.
    ///
    /// # Errors
    ///
    /// Returns the failure of `value`'s own formatting.
    fn push_display(&mut self, value: impl Display) -> fmt::Result
    where
        Self: Sized,
    {
        Pieces(self).write_fmt(format_args!("{value}"))
    }
}

/// The pieces a formatter writes, handed to a sink one by one.
struct Pieces<'s, S>(&'s mut S);

impl<S: CanonicalSink> Write for Pieces<'_, S> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.push_str(text);
        Ok(())
    }
}

/// Appended to a text being written.
impl CanonicalSink for String {
    fn push_str(&mut self, text: &str) {
        String::push_str(self, text);
    }
}

/// The canonical text of a value read from `read`, held as a slice of `read`
/// while it is the same text.
pub(crate) struct RewrittenText<'a> {
    /// The text the value was read from.
    read: &'a str,
    /// How many bytes of `read` the text written so far matches.
    matched: usize,
    /// The text written, once it differs from `read`.
    written: Option<String>,
}

impl<'a> RewrittenText<'a> {
    /// A text that has written nothing, of a value read from `read`.
    pub(crate) const fn new(read: &'a str) -> RewrittenText<'a> {
        RewrittenText {
            read,
            matched: 0,
            written: None,
        }
    }

    /// The text written: a slice of the text read when it is one.
    pub(crate) fn into_text(self) -> Cow<'a, str> {
        match self.written {
            Some(written) => Cow::Owned(written),
            None => Cow::Borrowed(self.read.get(..self.matched).unwrap_or_default()),
        }
    }
}

impl CanonicalSink for RewrittenText<'_> {
    fn push_str(&mut self, text: &str) {
        if let Some(written) = self.written.as_mut() {
            written.push_str(text);
            return;
        }
        let rest = self.read.get(self.matched..).unwrap_or_default();
        if rest.starts_with(text) {
            self.matched += text.len();
            return;
        }
        let mut written = String::with_capacity(self.read.len());
        written.push_str(self.read.get(..self.matched).unwrap_or_default());
        written.push_str(text);
        self.written = Some(written);
    }
}

#[cfg(test)]
mod tests {
    use crate::canonical_sink::{CanonicalSink, RewrittenText};
    use std::borrow::Cow;

    #[test]
    fn a_text_written_as_it_was_read_stays_a_slice_of_it() {
        let mut text = RewrittenText::new(r#"{"a":[1,"x"]} "#);
        for piece in ["{", r#""a""#, ":", "[", "1", ",", r#""x""#, "]", "}"] {
            text.push_str(piece);
        }
        assert!(matches!(text.into_text(), Cow::Borrowed(r#"{"a":[1,"x"]}"#)));
    }

    #[test]
    fn a_text_that_differs_is_copied_from_where_it_differs() {
        let mut text = RewrittenText::new(r#"{"a": 1.50}"#);
        for piece in ["{", r#""a""#, ":", "1.5", "}"] {
            text.push_str(piece);
        }
        assert!(matches!(text.into_text(), Cow::Owned(written) if written == r#"{"a":1.5}"#));
    }
}
