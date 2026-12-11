//! The one walk that admits a request text.
//!
//! The walk reads the text token by token ([`JsonTokens`]): it counts each
//! value against the limit the text is held to, checks every number, string
//! and member name, and tells its observer what it reads. Member names and
//! number spellings are borrowed from the text, so a text that is admitted
//! costs an allocation only where it spells a name with an escape, and for the
//! names each object is checked for repeats against.

use crate::{
    JsonNumberError,
    checked_decimal_from_json,
    held_text::{UnholdableCharacter, admit_held_text},
    json_value::{
        json_pointer::{JsonPointer, PathSegment},
        json_tokens::{JsonToken, JsonTokens},
        text_admission::{JsonNumberPathError, JsonTextRefusal, TextSite},
        text_observer::{JsonValueKind, MemberValue, TextLocation, TextObserver, WalkStep},
        value_census::ValueTally,
    },
    number_token::NumberToken,
};
use serde::de::Error as DeserializeError;
use std::{borrow::Cow, collections::HashSet, mem};

/// The first refusal one walk met.
#[derive(Debug)]
enum Refusal {
    /// A number outside the supported range.
    Number(JsonNumberPathError),
    /// A string the broker cannot hold, at this location.
    Unholdable(JsonPointer, TextSite, UnholdableCharacter),
    /// A member named twice in its object, at this location.
    DuplicateMember(JsonPointer),
}

/// What one token tells the walk, read off the token before the next one is.
enum Read<'de> {
    /// A scalar of this kind, with what it is checked for.
    Scalar(JsonValueKind, Checked<'de>),
    /// An array or an object opens.
    Open(Container),
    /// The innermost container closes.
    Close,
    /// The next member of the innermost object is named so.
    Name(Cow<'de, str>),
}

/// What a scalar is checked for.
enum Checked<'de> {
    /// Nothing.
    Nothing,
    /// A number, by its spelling.
    Number(&'de str),
    /// A string, already looked at for a character the broker cannot hold.
    Text(Result<(), UnholdableCharacter>),
}

/// A container being walked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    /// An array.
    Array,
    /// An object.
    Object,
}

/// How many member names an object is checked for repeats against by
/// comparing each with the next; past it the names are hashed.
const COMPARED_NAMES: usize = 8;

/// What the walk keeps of one open container.
enum Frame<'de> {
    /// An array, and the index of its next element.
    Array(usize),
    /// An object, and the names its members carried so far.
    Object(SeenNames<'de>),
}

/// The names the members of one object carried so far.
enum SeenNames<'de> {
    /// Few enough to compare: they start at this index of the walk's names.
    Compared(usize),
    /// Hashed, for an object of many members.
    Hashed(HashSet<Cow<'de, str>>),
}

/// A member value asked for as written, being walked.
struct Capture {
    /// How many steps the location of the value has.
    depth: usize,
    /// Where its text starts.
    start: usize,
}

/// Walk `text`, counting its values into `tally` when it is held to a limit
/// and telling `observer` what it reads.
///
/// # Errors
///
/// Returns [`JsonTextRefusal::Syntax`] for a text the token reader refuses,
/// trailing content and nesting past the broker's limit included, or once
/// `tally` passes its limit, and otherwise the first refusal in document
/// order.
pub(crate) fn walk_text<'de, O: TextObserver<'de>>(text: &'de [u8], tally: Option<&ValueTally>, observer: &mut O) -> Result<(), JsonTextRefusal> {
    let mut tokens = JsonTokens::new(text);
    let mut walk = AdmissionWalk {
        path: Vec::new(),
        names: Vec::new(),
        frames: Vec::new(),
        captures: Vec::new(),
        captured_next: false,
        refused: None,
        tally,
        observer,
    };
    while let Some(token) = tokens.next_token()? {
        let read = Read::of(token);
        walk.read(read, &tokens)?;
    }
    match walk.refused {
        None => Ok(()),
        Some(Refusal::Number(refused)) => Err(JsonTextRefusal::OutOfRange(refused)),
        Some(Refusal::Unholdable(path, site, source)) => Err(JsonTextRefusal::Unholdable { path, site, source }),
        Some(Refusal::DuplicateMember(path)) => Err(JsonTextRefusal::DuplicateMember { path }),
    }
}

impl<'de> Read<'de> {
    /// What `token` tells the walk.
    fn of(token: JsonToken<'de, '_>) -> Read<'de> {
        match token {
            JsonToken::Null => Read::Scalar(JsonValueKind::Null, Checked::Nothing),
            JsonToken::Boolean(_) => Read::Scalar(JsonValueKind::Boolean, Checked::Nothing),
            JsonToken::Number(spelling) => Read::Scalar(JsonValueKind::Number, Checked::Number(spelling)),
            JsonToken::String(text) => Read::Scalar(JsonValueKind::String, Checked::Text(admit_held_text(text.as_str()))),
            JsonToken::MemberName(name) => Read::Name(name.to_cow()),
            JsonToken::ArrayStart => Read::Open(Container::Array),
            JsonToken::ObjectStart => Read::Open(Container::Object),
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => Read::Close,
        }
    }
}

/// The state of one walk: where it stands, the first refusal it met, the
/// count it keeps and the observer it tells.
struct AdmissionWalk<'t, 'o, 'de, O> {
    /// The location of the value being read, root first.
    path: Vec<WalkStep<'de>>,
    /// The member names of the open objects whose names are compared, outer
    /// objects first.
    names: Vec<Cow<'de, str>>,
    /// The containers open, innermost last.
    frames: Vec<Frame<'de>>,
    /// The member values asked for as written that are being walked,
    /// innermost last.
    captures: Vec<Capture>,
    /// Whether the next value begun is a member value asked for as written.
    captured_next: bool,
    /// The first refusal met.
    refused: Option<Refusal>,
    /// The count of the values read, when the text is held to a limit.
    tally: Option<&'t ValueTally>,
    /// The reader told of what the walk reads.
    observer: &'o mut O,
}

impl<'de, O: TextObserver<'de>> AdmissionWalk<'_, '_, 'de, O> {
    /// Take what one token tells.
    ///
    /// # Errors
    ///
    /// Returns an error once the count passes its limit.
    fn read(&mut self, read: Read<'de>, tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error> {
        match read {
            Read::Name(name) => {
                self.name(name);
                Ok(())
            }
            Read::Scalar(kind, checked) => {
                self.begin(kind, tokens)?;
                match checked {
                    Checked::Nothing => {}
                    Checked::Number(spelling) => self.check_number(spelling),
                    Checked::Text(held) => self.check_text(held),
                }
                self.complete(tokens)
            }
            Read::Open(container) => {
                let kind = match container {
                    Container::Array => JsonValueKind::Array,
                    Container::Object => JsonValueKind::Object,
                };
                self.begin(kind, tokens)?;
                self.frames.push(match container {
                    Container::Array => Frame::Array(0),
                    Container::Object => Frame::Object(SeenNames::Compared(self.names.len())),
                });
                Ok(())
            }
            Read::Close => {
                if let Some(Frame::Object(SeenNames::Compared(first))) = self.frames.pop() {
                    self.names.truncate(first);
                }
                self.complete(tokens)
            }
        }
    }

    /// A value of `kind` begins at the current location: step into it, count
    /// it, and tell the observer of it.
    ///
    /// # Errors
    ///
    /// Returns an error carrying the limit once the count passes it.
    fn begin(&mut self, kind: JsonValueKind, tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error> {
        if let Some(Frame::Array(next)) = self.frames.last_mut() {
            self.path.push(WalkStep::Index(*next));
            *next += 1;
        }
        if mem::take(&mut self.captured_next) {
            self.captures.push(Capture {
                depth: self.path.len(),
                start: tokens.value_start(),
            });
        }
        if let Some(tally) = self.tally {
            tally.admit_one().map_err(<sonic_rs::Error as DeserializeError>::custom)?;
        }
        self.observer.value(TextLocation::new(&self.path), kind);
        Ok(())
    }

    /// The value at the current location is read to its end: hand it over
    /// when it was asked for as written, and step out of it.
    ///
    /// # Errors
    ///
    /// Returns the token reader's error for a span it did not read, which a
    /// value it just read never is.
    fn complete(&mut self, tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error> {
        if let Some(capture) = self.captures.pop_if(|capture| capture.depth == self.path.len()) {
            let written = tokens.written_since(capture.start)?;
            if let Some((WalkStep::Member(name), object)) = self.path.split_last() {
                self.observer.captured(TextLocation::new(object), name, written);
            }
        }
        if !self.frames.is_empty() {
            self.path.pop();
        }
        Ok(())
    }

    /// The innermost object names its next member `name`: check the name,
    /// ask the observer how its value is read, and step into it.
    fn name(&mut self, name: Cow<'de, str>) {
        self.check_name(&name);
        // clone: the walk keeps the name after moving it into its location
        if !self.remember(name.clone()) {
            self.refuse_repeat(&name);
        }
        let read = self.observer.member(TextLocation::new(&self.path), &name);
        self.captured_next = read == MemberValue::Captured;
        self.path.push(WalkStep::Member(name));
    }

    /// Keep `name` as a member name of the innermost object; `false` when the
    /// object named a member so before.
    fn remember(&mut self, name: Cow<'de, str>) -> bool {
        let Some(Frame::Object(seen)) = self.frames.last_mut() else {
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
                    let mut hashed: HashSet<Cow<'de, str>> = self.names.drain(*first..).collect();
                    hashed.insert(name);
                    *seen = SeenNames::Hashed(hashed);
                }
                true
            }
            SeenNames::Hashed(hashed) => hashed.insert(name),
        }
    }

    /// Check one number spelling, recording the first refusal.
    ///
    /// A spelling without an exponent whose digits lie in range is accepted
    /// without building its decimal, so a text of millions of ordinates is
    /// checked without an allocation per number.
    fn check_number(&mut self, spelling: &str) {
        if self.refused.is_some() || NumberToken::parse(spelling).is_some_and(|token| token.is_plainly_within_range()) {
            return;
        }
        if let Err(source) = checked_decimal_from_json(spelling) {
            self.refuse_number(source);
        }
    }

    /// Record `source` as the refusal of the number at the current location.
    fn refuse_number(&mut self, source: JsonNumberError) {
        let path = self.location();
        self.refused = Some(Refusal::Number(JsonNumberPathError { path, source }));
    }

    /// Refuse the member `name` of the object at the current location if it
    /// holds a character the broker cannot hold, unless an earlier refusal
    /// stands.
    fn check_name(&mut self, name: &str) {
        if self.refused.is_none()
            && let Err(source) = admit_held_text(name)
        {
            self.refused = Some(Refusal::Unholdable(self.member_location(name), TextSite::MemberName, source));
        }
    }

    /// Refuse the string at the current location if `held` found a character
    /// the broker cannot hold in it, unless an earlier refusal stands.
    fn check_text(&mut self, held: Result<(), UnholdableCharacter>) {
        if self.refused.is_none()
            && let Err(source) = held
        {
            self.refused = Some(Refusal::Unholdable(self.location(), TextSite::Value, source));
        }
    }

    /// Refuse the member `name` of the object at the current location, which
    /// the object named before, unless an earlier refusal stands.
    fn refuse_repeat(&mut self, name: &str) {
        if self.refused.is_none() {
            self.refused = Some(Refusal::DuplicateMember(self.member_location(name)));
        }
    }

    /// The location of the member `name` of the object at the current
    /// location.
    fn member_location(&self, name: &str) -> JsonPointer {
        let location = TextLocation::new(&self.path);
        let segments: Vec<_> = location.segments().chain([PathSegment::Member(name)]).collect();
        JsonPointer::from_walk(&segments)
    }

    /// The location of the value being read.
    fn location(&self) -> JsonPointer {
        TextLocation::new(&self.path).pointer()
    }
}
