//! The one pass that writes the canonical text of a JSON value.
//!
//! The value is read token by token, once, with the containers it is inside
//! kept on a stack of its own rather than on the call stack, so a value
//! nesting as deep as the broker admits is written in a pass over its text
//! and in as little stack as a flat one. Whitespace goes, each number takes
//! the canonical spelling [`CanonicalSpelling`] gives it, strings are written
//! as the text writes them or again from their characters, member names are
//! quoted again, members keep their written order, and the first member named
//! twice in one object, number outside the supported range or container past
//! the nesting the broker admits is refused where it stands.

use crate::{
    admission::{Located, Refusal, StringSpelling},
    canonical_sink::CanonicalSink,
    json_text::quoting,
    piece::JsonPiece,
};
use andromeda_ngsi_ld_number::{
    canonical_spelling::CanonicalSpelling,
    json_value::{
        JSON_NESTING_LIMIT,
        json_pointer::JsonPointerSegment,
        json_tokens::{JsonToken, JsonTokens},
    },
};
use std::{borrow::Cow, collections::HashSet, fmt};

/// How many member names an object is checked for repeats against by
/// comparing each with the next; past it the names are hashed.
const COMPARED_NAMES: usize = 8;

/// One container open around the value being written.
enum Open<'a> {
    /// An array, and how many elements it has.
    Array(usize),
    /// An object, the names its members carried so far, and the name of the
    /// member being written.
    Object(SeenNames<'a>, Option<Cow<'a, str>>),
}

/// The names the members of one object carried so far.
enum SeenNames<'a> {
    /// Few enough to compare: they start at this index of the walk's names.
    Compared(usize),
    /// Hashed, for an object of many members.
    Hashed(HashSet<Cow<'a, str>>),
}

/// Write the canonical text of `piece`, which stands `depth` containers deep,
/// into `written`.
///
/// # Errors
///
/// Returns the first refusal in document order, located below the piece: a
/// member named twice in one object, a number outside the supported range, a
/// container nesting past [`JSON_NESTING_LIMIT`] counted from the root of the
/// document the piece stands in, or text that is no JSON value.
pub(crate) fn write_canonical<S: CanonicalSink>(piece: JsonPiece<'_>, written: &mut S, depth: usize, strings: StringSpelling) -> Result<(), Located> {
    let text = piece.text();
    let mut walk = LiteralWalk {
        tokens: JsonTokens::of_text(text),
        open: Vec::new(),
        names: Vec::new(),
        enclosing: depth,
        strings,
    };
    walk.write(written)
}

/// The state of one pass.
struct LiteralWalk<'a> {
    /// The tokens of the piece.
    tokens: JsonTokens<'a>,
    /// The containers open, innermost last.
    open: Vec<Open<'a>>,
    /// The member names of the open objects whose names are compared, outer
    /// objects first.
    names: Vec<Cow<'a, str>>,
    /// How many containers enclose the piece in its document.
    enclosing: usize,
    /// How strings are written.
    strings: StringSpelling,
}

/// What one token asks the walk to write, read off the token before the
/// next one is.
enum Step<'a> {
    /// A literal: `null`, `true` or `false`.
    Literal(&'static str),
    /// A number, by its spelling.
    Number(&'a str),
    /// A string to be written as the text writes it.
    StringAsWritten,
    /// A string written again from its characters, and the formatter's
    /// failure if the writing failed.
    StringRewritten(fmt::Result),
    /// A container opens.
    Open(Container),
    /// The innermost container closes.
    Close(Container),
    /// The next member of the innermost object is named so.
    Name(Cow<'a, str>),
}

/// A kind of container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    /// An array.
    Array,
    /// An object.
    Object,
}

impl<'a> Step<'a> {
    /// What `token` asks the walk to write when strings are spelled as
    /// `strings` says. A string written again from its characters is written
    /// into `written` at once, since its characters last only until the next
    /// token is read.
    fn of<S: CanonicalSink>(token: JsonToken<'a, '_>, strings: StringSpelling, written: &mut S) -> Step<'a> {
        match token {
            JsonToken::Null => Step::Literal("null"),
            JsonToken::Boolean(true) => Step::Literal("true"),
            JsonToken::Boolean(false) => Step::Literal("false"),
            JsonToken::Number(spelling) => Step::Number(spelling),
            JsonToken::String(text) => match strings {
                StringSpelling::AsWritten => Step::StringAsWritten,
                StringSpelling::Rewritten => Step::StringRewritten(written.push_display(quoting(text.as_str()))),
            },
            JsonToken::MemberName(name) => Step::Name(name.to_cow()),
            JsonToken::ArrayStart => Step::Open(Container::Array),
            JsonToken::ObjectStart => Step::Open(Container::Object),
            JsonToken::ArrayEnd => Step::Close(Container::Array),
            JsonToken::ObjectEnd => Step::Close(Container::Object),
        }
    }
}

impl<'a> LiteralWalk<'a> {
    /// Write every token of the piece.
    fn write<S: CanonicalSink>(&mut self, written: &mut S) -> Result<(), Located> {
        loop {
            let strings = self.strings;
            let open = &mut self.open;
            let read = self.tokens.next_token().map(|token| {
                token.map(|token| {
                    if token.begins_value() {
                        separate(open, written);
                    }
                    Step::of(token, strings, written)
                })
            });
            let step = match read {
                Ok(Some(step)) => step,
                Ok(None) => return Ok(()),
                Err(_) if self.tokens.refused_nesting() => {
                    self.count_element();
                    return Err(self.refusal(Refusal::TooDeep));
                }
                Err(source) => return Err(self.refusal(Refusal::Syntax(source))),
            };
            self.take(step, written)?;
        }
    }

    /// Write what `step` asks for.
    fn take<S: CanonicalSink>(&mut self, step: Step<'a>, written: &mut S) -> Result<(), Located> {
        match step {
            Step::Literal(literal) => written.push_str(literal),
            Step::Number(spelling) => match CanonicalSpelling::of(spelling) {
                Ok(CanonicalSpelling::AsWritten(canonical)) => written.push_str(canonical),
                Ok(CanonicalSpelling::Rewritten(number)) => written.push_display(number).map_err(|source| self.refusal(Refusal::Text(source)))?,
                Err(source) => return Err(self.refusal(Refusal::Number(source))),
            },
            Step::StringAsWritten => {
                let spelled = self.tokens.written_since(self.tokens.value_start());
                written.push_str(spelled.map_err(|source| self.refusal(Refusal::Syntax(source)))?);
            }
            Step::StringRewritten(quoted) => quoted.map_err(|source| self.refusal(Refusal::Text(source)))?,
            Step::Open(container) => {
                if self.enclosing.saturating_add(self.open.len()) >= JSON_NESTING_LIMIT {
                    return Err(self.refusal(Refusal::TooDeep));
                }
                self.open.push(match container {
                    Container::Array => {
                        written.push_str("[");
                        Open::Array(0)
                    }
                    Container::Object => {
                        written.push_str("{");
                        Open::Object(SeenNames::Compared(self.names.len()), None)
                    }
                });
            }
            Step::Close(Container::Array) => {
                written.push_str("]");
                self.open.pop();
            }
            Step::Close(Container::Object) => {
                written.push_str("}");
                if let Some(Open::Object(SeenNames::Compared(first), _)) = self.open.pop() {
                    self.names.truncate(first);
                }
            }
            Step::Name(name) => {
                // clone: the walk keeps the name after moving it into its location
                let repeated = !self.remember(name.clone());
                if !self.is_first_member() {
                    written.push_str(",");
                }
                let quoted = written.push_display(quoting(&name));
                self.name_member(name);
                if repeated {
                    return Err(self.refusal(Refusal::DuplicateMember));
                }
                quoted.map_err(|source| self.refusal(Refusal::Text(source)))?;
                written.push_str(":");
            }
        }
        Ok(())
    }

    /// Count an element begun in the innermost array, whose container the
    /// reader refused before handing it over.
    fn count_element(&mut self) {
        if let Some(Open::Array(elements)) = self.open.last_mut() {
            *elements += 1;
        }
    }

    /// Whether the member named next is the first of the innermost object.
    fn is_first_member(&self) -> bool {
        match self.open.last() {
            Some(Open::Object(_, current)) => current.is_none(),
            Some(Open::Array(_)) | None => true,
        }
    }

    /// Make `name` the member being written in the innermost object.
    fn name_member(&mut self, name: Cow<'a, str>) {
        if let Some(Open::Object(_, current)) = self.open.last_mut() {
            *current = Some(name);
        }
    }

    /// Keep `name` as a member name of the innermost object; `false` when the
    /// object named a member so before.
    fn remember(&mut self, name: Cow<'a, str>) -> bool {
        let Some(Open::Object(seen, _)) = self.open.last_mut() else {
            return true;
        };
        match seen {
            SeenNames::Compared(first) => {
                let earlier = self.names.get(*first..).unwrap_or_default();
                if earlier.contains(&name) {
                    return false;
                }
                if earlier.len() < COMPARED_NAMES {
                    self.names.push(name);
                } else {
                    let mut hashed: HashSet<Cow<'a, str>> = self.names.drain(*first..).collect();
                    hashed.insert(name);
                    *seen = SeenNames::Hashed(hashed);
                }
                true
            }
            SeenNames::Hashed(hashed) => hashed.insert(name),
        }
    }

    /// `refusal`, located at the value the walk stands at: the containers
    /// open, and the member or element being written in the innermost.
    fn refusal(&self, refusal: Refusal) -> Located {
        let path = self
            .open
            .iter()
            .filter_map(|open| match open {
                Open::Array(0) => None,
                Open::Array(elements) => Some(JsonPointerSegment::Index(elements - 1)),
                Open::Object(_, current) => current.as_deref().map(|name| JsonPointerSegment::Member(Box::from(name))),
            })
            .collect();
        Located::at(refusal, path)
    }
}

/// Write the comma before a value that is not the first element of the
/// innermost of the `open` containers, when that is an array, and count the
/// element.
fn separate<S: CanonicalSink>(open: &mut [Open<'_>], written: &mut S) {
    if let Some(Open::Array(elements)) = open.last_mut() {
        if *elements > 0 {
            written.push_str(",");
        }
        *elements += 1;
    }
}
