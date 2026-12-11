//! Reading one JSON text token by token, in one pass, with every number's
//! spelling.
//!
//! A walk over untyped JSON (the admission of a request text, a count of its
//! values, a geometry's positions) needs each number as written: a serde
//! visitor is handed a number as a 64-bit integer or a double, which loses the
//! sign of `-0`, the spelling of `1E2` and every digit past a double's, and
//! cannot hold `1e400` at all. The reader here hands each number over as its
//! text and each string and member name borrowed from the text unless it is
//! written with an escape, and builds nothing.
//!
//! It drives sonic-rs's own parser, so the grammar, the escapes, the UTF-8 of
//! strings and the number syntax are checked exactly as every typed decode
//! checks them. The nesting is held to [`JSON_NESTING_LIMIT`] containers: the
//! next container is refused as a syntax error where it opens.

use crate::json_value::JSON_NESTING_LIMIT;
use sonic_rs::{
    Read,
    error::ErrorCode,
    parser::{Parser, Reference},
};
use std::{borrow::Cow, str};

/// One token of a JSON text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonToken<'de, 's> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean(bool),
    /// A number, as spelled in the text (IETF RFC 8259 section 6 grammar).
    Number(&'de str),
    /// A string value.
    String(TokenText<'de, 's>),
    /// The name of the next member of the open object.
    MemberName(TokenText<'de, 's>),
    /// The opening of an array.
    ArrayStart,
    /// The end of the open array.
    ArrayEnd,
    /// The opening of an object.
    ObjectStart,
    /// The end of the open object.
    ObjectEnd,
}

impl JsonToken<'_, '_> {
    /// Whether the token begins a value: a scalar, or the opening of an
    /// array or an object.
    #[must_use]
    pub const fn begins_value(&self) -> bool {
        match self {
            JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) | JsonToken::ArrayStart | JsonToken::ObjectStart => true,
            JsonToken::MemberName(_) | JsonToken::ArrayEnd | JsonToken::ObjectEnd => false,
        }
    }
}

/// The text of a string or a member name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenText<'de, 's> {
    /// Written without an escape: a slice of the text.
    Borrowed(&'de str),
    /// Written with an escape: unescaped into the reader's scratch space,
    /// valid until the next token is read.
    Unescaped(&'s str),
}

impl<'de> TokenText<'de, '_> {
    /// The text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match *self {
            TokenText::Borrowed(text) | TokenText::Unescaped(text) => text,
        }
    }

    /// The text, kept past the next token: borrowed when written without an
    /// escape, copied otherwise.
    #[must_use]
    pub fn to_cow(self) -> Cow<'de, str> {
        match self {
            TokenText::Borrowed(text) => Cow::Borrowed(text),
            TokenText::Unescaped(text) => Cow::Owned(text.to_owned()),
        }
    }
}

/// What the reader expects next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expecting {
    /// The one value of the text.
    Document,
    /// The first element of an array just opened, or its end.
    FirstElement,
    /// A comma and the next element, or the end of the array.
    NextElement,
    /// The first member name of an object just opened, or its end.
    FirstMember,
    /// A comma and the next member name, or the end of the object.
    NextMember,
    /// A colon and the value of the member just named.
    MemberValue,
    /// Nothing but whitespace after the value of the text.
    End,
    /// Nothing: the text was read to its end.
    Finished,
}

/// The kind of a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    /// An array.
    Array,
    /// An object.
    Object,
}

/// The containers open at the reader's position, innermost last.
///
/// [`JSON_NESTING_LIMIT`] containers fit one bit each into the kinds, so the
/// reader keeps its whole nesting without an allocation.
#[derive(Clone, Copy, Debug, Default)]
struct OpenContainers {
    /// Bit `n` set when the container `n` levels deep is an object.
    objects: u128,
    /// How many containers are open.
    depth: usize,
}

impl OpenContainers {
    /// Whether one more container can open within the limit.
    const fn has_room(self) -> bool {
        self.depth < JSON_NESTING_LIMIT
    }

    /// Open a container of `kind`.
    const fn open(&mut self, kind: Container) {
        match kind {
            Container::Object => self.objects |= 1_u128 << self.depth,
            Container::Array => self.objects &= !(1_u128 << self.depth),
        }
        self.depth += 1;
    }

    /// Close the innermost container.
    const fn close(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// What follows a value completed at this nesting.
    const fn after_value(self) -> Expecting {
        match self.depth.checked_sub(1) {
            None => Expecting::End,
            Some(innermost) if (self.objects & (1_u128 << innermost)) == 0 => Expecting::NextElement,
            Some(_) => Expecting::NextMember,
        }
    }
}

/// The text a reader reads.
#[derive(Clone, Copy, Debug)]
enum Input<'de> {
    /// Bytes, checked as UTF-8 where the reader reads them.
    Bytes(&'de [u8]),
    /// Text, UTF-8 already.
    Text(&'de str),
}

/// A reader handing out the tokens of one JSON text in order.
pub struct JsonTokens<'de> {
    /// The text read.
    input: Input<'de>,
    /// sonic-rs's parser over the text.
    parser: Parser<Read<'de>>,
    /// Where strings written with an escape are unescaped.
    scratch: Vec<u8>,
    /// What comes next.
    expecting: Expecting,
    /// The containers open.
    open: OpenContainers,
    /// The offset of the first byte of the last value begun.
    value_start: usize,
    /// Whether the reader refused a container past the nesting limit.
    nesting_refused: NestingRefusal,
}

/// Whether a reader refused a container for opening past the nesting limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NestingRefusal {
    /// It did not.
    None,
    /// It did: the last error it gave is that refusal.
    Refused,
}

impl<'de> JsonTokens<'de> {
    /// A reader at the start of the bytes `text`, which it checks as UTF-8:
    /// sonic-rs finds the first byte that is not up front, every string and
    /// member name is refused when it holds one, and any other byte outside
    /// ASCII breaks the grammar.
    #[must_use]
    pub fn new(text: &'de [u8]) -> JsonTokens<'de> {
        JsonTokens::reading(Input::Bytes(text), Read::from(text))
    }

    /// A reader at the start of `text`, UTF-8 already, which it does not check
    /// again.
    #[must_use]
    pub fn of_text(text: &'de str) -> JsonTokens<'de> {
        JsonTokens::reading(Input::Text(text), Read::from(text))
    }

    /// A reader of `input` through sonic-rs's reader `read` over it.
    fn reading(input: Input<'de>, read: Read<'de>) -> JsonTokens<'de> {
        JsonTokens {
            input,
            parser: Parser::new(read),
            scratch: Vec::new(),
            expecting: Expecting::Document,
            open: OpenContainers::default(),
            value_start: 0,
            nesting_refused: NestingRefusal::None,
        }
    }

    /// How many containers are open around the next token.
    #[must_use]
    pub const fn depth(&self) -> usize {
        self.open.depth
    }

    /// Whether the error the reader gave refused a container opening past
    /// [`JSON_NESTING_LIMIT`], rather than the grammar of the text.
    #[must_use]
    pub const fn refused_nesting(&self) -> bool {
        matches!(self.nesting_refused, NestingRefusal::Refused)
    }

    /// The offset of the first byte of the value the last scalar,
    /// [`JsonToken::ArrayStart`] or [`JsonToken::ObjectStart`] began.
    #[must_use]
    pub const fn value_start(&self) -> usize {
        self.value_start
    }

    /// The text from `start`, a [`JsonTokens::value_start`], to the end of the
    /// last token read: the value as written once its last token is read.
    ///
    /// # Errors
    ///
    /// Returns a syntax error when `start` lies past the last token or the
    /// span is no UTF-8, which a span of tokens this reader read never is.
    pub fn written_since(&self, start: usize) -> Result<&'de str, sonic_rs::Error> {
        let end = self.parser.offset();
        let span = match self.input {
            Input::Text(text) => text.get(start..end),
            Input::Bytes(text) => text.get(start..end).and_then(|span| str::from_utf8(span).ok()),
        };
        span.ok_or_else(|| self.parser.error(ErrorCode::InvalidUTF8))
    }

    /// Read the next value to its end without handing out its tokens, and
    /// give its text as written.
    ///
    /// # Errors
    ///
    /// Returns the reader's error as [`JsonTokens::next_token`] does, and a
    /// syntax error when no value comes next.
    pub fn written_value(&mut self) -> Result<&'de str, sonic_rs::Error> {
        let floor = self.open.depth;
        if self.next_token()?.is_none_or(|token| !token.begins_value()) {
            return Err(self.parser.error(ErrorCode::InvalidJsonValue));
        }
        let start = self.value_start;
        while self.open.depth > floor {
            self.next_token()?;
        }
        self.written_since(start)
    }

    /// The next token, or `None` once the one value of the text is read and
    /// only whitespace follows it.
    ///
    /// # Errors
    ///
    /// Returns sonic-rs's syntax error, positioned, for text that is not one
    /// JSON value (trailing content included), and for a container opening
    /// [`JSON_NESTING_LIMIT`] containers deep.
    pub fn next_token(&mut self) -> Result<Option<JsonToken<'de, '_>>, sonic_rs::Error> {
        let first = match self.expecting {
            Expecting::Finished => return Ok(None),
            Expecting::Document => self.next_byte()?,
            Expecting::FirstElement => match self.next_byte()? {
                b']' => return Ok(Some(self.close(JsonToken::ArrayEnd))),
                first => first,
            },
            Expecting::NextElement => match self.next_byte()? {
                b',' => self.next_byte()?,
                b']' => return Ok(Some(self.close(JsonToken::ArrayEnd))),
                _ => return Err(self.parser.error(ErrorCode::ExpectedArrayCommaOrEnd)),
            },
            Expecting::FirstMember => match self.next_byte()? {
                b'"' => return self.member_name(),
                b'}' => return Ok(Some(self.close(JsonToken::ObjectEnd))),
                _ => return Err(self.parser.error(ErrorCode::ExpectObjectKeyOrEnd)),
            },
            Expecting::NextMember => match self.next_byte()? {
                b',' => match self.next_byte()? {
                    b'"' => return self.member_name(),
                    b'}' => return Err(self.parser.error(ErrorCode::TrailingComma)),
                    _ => return Err(self.parser.error(ErrorCode::ExpectObjectKeyOrEnd)),
                },
                b'}' => return Ok(Some(self.close(JsonToken::ObjectEnd))),
                _ => return Err(self.parser.error(ErrorCode::ExpectedObjectCommaOrEnd)),
            },
            Expecting::MemberValue => match self.next_byte()? {
                b':' => self.next_byte()?,
                _ => return Err(self.parser.error(ErrorCode::ExpectedColon)),
            },
            Expecting::End => {
                return match self.parser.skip_space() {
                    None => {
                        self.expecting = Expecting::Finished;
                        Ok(None)
                    }
                    Some(_) => Err(self.parser.error(ErrorCode::TrailingCharacters)),
                };
            }
        };
        self.value(first).map(Some)
    }

    /// The next byte past whitespace.
    fn next_byte(&mut self) -> Result<u8, sonic_rs::Error> {
        self.parser.skip_space().ok_or_else(|| self.parser.error(ErrorCode::EofWhileParsing))
    }

    /// The token of the value whose first byte, `first`, was just read.
    fn value(&mut self, first: u8) -> Result<JsonToken<'de, '_>, sonic_rs::Error> {
        self.value_start = self.parser.offset().saturating_sub(1);
        let token = match first {
            b'[' | b'{' => {
                if !self.open.has_room() {
                    self.nesting_refused = NestingRefusal::Refused;
                    return Err(self.parser.error(ErrorCode::RecursionLimitExceeded));
                }
                let (kind, expecting, token) = if first == b'{' {
                    (Container::Object, Expecting::FirstMember, JsonToken::ObjectStart)
                } else {
                    (Container::Array, Expecting::FirstElement, JsonToken::ArrayStart)
                };
                self.open.open(kind);
                self.expecting = expecting;
                return Ok(token);
            }
            b'"' => {
                self.expecting = self.open.after_value();
                return match self.parser.parse_str(&mut self.scratch)? {
                    Reference::Borrowed(text) => Ok(JsonToken::String(TokenText::Borrowed(text))),
                    Reference::Copied(text) => Ok(JsonToken::String(TokenText::Unescaped(text))),
                };
            }
            b't' => self.parser.parse_literal("rue").map(|()| JsonToken::Boolean(true))?,
            b'f' => self.parser.parse_literal("alse").map(|()| JsonToken::Boolean(false))?,
            b'n' => self.parser.parse_literal("ull").map(|()| JsonToken::Null)?,
            b'-' | b'0'..=b'9' => JsonToken::Number(self.parser.skip_number(first)?),
            _ => return Err(self.parser.error(ErrorCode::InvalidJsonValue)),
        };
        self.expecting = self.open.after_value();
        Ok(token)
    }

    /// The member name whose opening quotation mark was just read.
    fn member_name(&mut self) -> Result<Option<JsonToken<'de, '_>>, sonic_rs::Error> {
        self.expecting = Expecting::MemberValue;
        Ok(Some(match self.parser.parse_str(&mut self.scratch)? {
            Reference::Borrowed(name) => JsonToken::MemberName(TokenText::Borrowed(name)),
            Reference::Copied(name) => JsonToken::MemberName(TokenText::Unescaped(name)),
        }))
    }

    /// Close the innermost container with `token`.
    const fn close(&mut self, token: JsonToken<'de, 'static>) -> JsonToken<'de, 'static> {
        self.open.close();
        self.expecting = self.open.after_value();
        token
    }
}

#[cfg(test)]
mod tests;
