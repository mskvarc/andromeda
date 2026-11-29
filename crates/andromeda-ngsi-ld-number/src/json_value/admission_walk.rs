//! The one streaming walk that admits a request text.
//!
//! The walk drives `serde_json`'s reader through every value of the text: it
//! counts each value against the limit the text is held to, checks every
//! number, string and member name, and tells its observer what it reads. Member
//! names and number tokens are borrowed from the text, so a text that is
//! admitted costs an allocation only where it spells a name with an escape,
//! and for the names each object is checked for repeats against.

use crate::{
    JsonNumberError,
    checked_decimal_from_json,
    held_text::{UnholdableCharacter, admit_held_text},
    json_value::{
        json_pointer::{JsonPointer, PathSegment},
        reader_private_members::SERDE_JSON_PRIVATE_MEMBER_PREFIX,
        text_admission::{JsonNumberPathError, JsonTextRefusal, TextSite},
        text_observer::{JsonValueKind, MemberValue, TextLocation, TextObserver, WalkStep},
        value_census::{MemberName, ValueTally},
    },
    number_token::NumberToken,
};
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, MapAccess, SeqAccess, Visitor};
use serde_json::{Deserializer as JsonReader, value::RawValue};
use std::{borrow::Cow, cell::RefCell, collections::HashSet, fmt};

/// The reader's refusal of a number token that follows no JSON number
/// grammar.
const UNREADABLE_TOKEN: &str = "invalid number";

/// The first refusal one walk met.
#[derive(Debug)]
enum Refusal {
    /// A number outside the supported range.
    Number(JsonNumberPathError),
    /// A string the broker cannot hold, at this location.
    Unholdable(JsonPointer, TextSite, UnholdableCharacter),
    /// A member named with the reader's reserved prefix, at this location.
    ReservedMemberName(JsonPointer),
    /// A member named twice in its object, at this location.
    DuplicateMember(JsonPointer),
}

/// Walk `text`, counting its values into `tally` when it is held to a limit
/// and telling `observer` what it reads.
///
/// # Errors
///
/// Returns [`JsonTextRefusal::Syntax`] for a text the streaming reader
/// refuses, trailing content included, or once `tally` passes its limit, and
/// otherwise the first refusal in document order.
pub(crate) fn walk_text<'de, O: TextObserver<'de>>(text: &'de [u8], tally: Option<&ValueTally>, observer: &mut O) -> Result<(), JsonTextRefusal> {
    let walk = AdmissionWalk {
        path: RefCell::default(),
        refused: RefCell::default(),
        tally,
        observer: RefCell::new(observer),
    };
    let mut reader = JsonReader::from_slice(text);
    walk.seed().deserialize(&mut reader).and_then(|()| reader.end())?;
    match walk.refused.into_inner() {
        None => Ok(()),
        Some(Refusal::Number(refused)) => Err(JsonTextRefusal::OutOfRange(refused)),
        Some(Refusal::Unholdable(path, site, source)) => Err(JsonTextRefusal::Unholdable { path, site, source }),
        Some(Refusal::ReservedMemberName(path)) => Err(JsonTextRefusal::ReservedMemberName { path }),
        Some(Refusal::DuplicateMember(path)) => Err(JsonTextRefusal::DuplicateMember { path }),
    }
}

/// The state of one walk: where it stands, the first refusal it met, the
/// count it keeps and the observer it tells.
struct AdmissionWalk<'t, 'o, 'de, O> {
    /// The location of the value being read, root first.
    path: RefCell<Vec<WalkStep<'de>>>,
    /// The first refusal met.
    refused: RefCell<Option<Refusal>>,
    /// The count of the values read, when the text is held to a limit.
    tally: Option<&'t ValueTally>,
    /// The reader told of what the walk reads.
    observer: RefCell<&'o mut O>,
}

impl<'t, 'o, 'de, O: TextObserver<'de>> AdmissionWalk<'t, 'o, 'de, O> {
    /// A seed reading one value of this walk.
    const fn seed(&self) -> AdmissionSeed<'_, 't, 'o, 'de, O> {
        AdmissionSeed { walk: self }
    }

    /// Count a value of `kind` reached at the current location and tell the
    /// observer of it.
    ///
    /// # Errors
    ///
    /// Returns the reader's error carrying the limit once the count passes it.
    fn reached<E: DeserializeError>(&self, kind: JsonValueKind) -> Result<(), E> {
        if let Some(tally) = self.tally {
            tally.count()?;
        }
        self.observer.borrow_mut().value(TextLocation::new(&self.path.borrow()), kind);
        Ok(())
    }

    /// How the value of the member `name` of the object at the current
    /// location is read, as the observer asks.
    fn member_value(&self, name: &str) -> MemberValue {
        self.observer.borrow_mut().member(TextLocation::new(&self.path.borrow()), name)
    }

    /// Hand the value of the member `name` of the object at the current
    /// location to the observer as written.
    fn capture(&self, name: &str, value: &'de RawValue) {
        self.observer.borrow_mut().captured(TextLocation::new(&self.path.borrow()), name, value);
    }

    /// Check one number token, recording the first refusal.
    ///
    /// A token without an exponent whose digits lie in range is accepted
    /// without building its decimal, so a text of millions of ordinates is
    /// checked without an allocation per number.
    ///
    /// # Errors
    ///
    /// Returns the reader's error for a token that is no JSON number at all,
    /// which only an object spelling out the reader's private number member
    /// can carry and which a parse of the text refuses as well.
    fn check<E: DeserializeError>(&self, token: &str) -> Result<(), E> {
        let Some(parsed) = NumberToken::parse(token) else {
            return Err(E::custom(UNREADABLE_TOKEN));
        };
        if self.refused.borrow().is_some() || parsed.is_plainly_within_range() {
            return Ok(());
        }
        if let Err(source) = checked_decimal_from_json(token) {
            self.refuse(source);
        }
        Ok(())
    }

    /// Record `source` as the refusal of the number at the current location.
    fn refuse(&self, source: JsonNumberError) {
        let path = self.location();
        *self.refused.borrow_mut() = Some(Refusal::Number(JsonNumberPathError { path, source }));
    }

    /// Refuse the member `name` of the object at the current location if it
    /// holds a character the broker cannot hold or the reader reserves its
    /// prefix, unless an earlier refusal stands.
    fn check_name(&self, name: &str) {
        if self.refused.borrow().is_some() {
            return;
        }
        let refusal = match admit_held_text(name) {
            Err(source) => Refusal::Unholdable(self.member_location(name), TextSite::MemberName, source),
            Ok(()) if name.starts_with(SERDE_JSON_PRIVATE_MEMBER_PREFIX) => Refusal::ReservedMemberName(self.member_location(name)),
            Ok(()) => return,
        };
        *self.refused.borrow_mut() = Some(refusal);
    }

    /// Refuse the string value `text` at the current location if it holds a
    /// character the broker cannot hold, unless an earlier refusal stands.
    fn check_text(&self, text: &str) {
        if self.refused.borrow().is_none()
            && let Err(source) = admit_held_text(text)
        {
            *self.refused.borrow_mut() = Some(Refusal::Unholdable(self.location(), TextSite::Value, source));
        }
    }

    /// Refuse the member `name` of the object at the current location, which
    /// the object named before, unless an earlier refusal stands.
    fn refuse_repeat(&self, name: &str) {
        if self.refused.borrow().is_none() {
            *self.refused.borrow_mut() = Some(Refusal::DuplicateMember(self.member_location(name)));
        }
    }

    /// The location of the member `name` of the object at the current
    /// location.
    fn member_location(&self, name: &str) -> JsonPointer {
        let path = self.path.borrow();
        let location = TextLocation::new(&path);
        let segments: Vec<_> = location.segments().chain([PathSegment::Member(name)]).collect();
        JsonPointer::from_walk(&segments)
    }

    /// The location of the value being read.
    fn location(&self) -> JsonPointer {
        TextLocation::new(&self.path.borrow()).pointer()
    }

    /// Read the value at `step` below the current location with `read`.
    fn below<T, E>(&self, step: WalkStep<'de>, read: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        self.path.borrow_mut().push(step);
        let read = read();
        self.path.borrow_mut().pop();
        read
    }

    /// Read the members of an object whose first member is `first`, which
    /// is no number token.
    fn object<A: MapAccess<'de>>(&self, first: Cow<'de, str>, mut members: A) -> Result<(), A::Error> {
        let mut name = first;
        let mut seen: HashSet<Cow<'de, str>> = HashSet::new();
        loop {
            self.check_name(&name);
            // clone: the set keeps the name after the walk moves it into its location
            if !seen.insert(name.clone()) {
                self.refuse_repeat(&name);
            }
            match self.member_value(&name) {
                MemberValue::Walked => self.below(WalkStep::Member(name), || members.next_value_seed(self.seed()))?,
                MemberValue::Captured => {
                    let written: &'de RawValue = members.next_value()?;
                    self.capture(&name, written);
                    // The captured text is one JSON value the reader already
                    // accepted, walked as the rest of the text is.
                    self.below(WalkStep::Member(name), || {
                        self.seed().deserialize(&mut JsonReader::from_str(written.get())).map_err(A::Error::custom)
                    })?;
                }
            }
            match members.next_key_seed(NameSeed)? {
                Some(next) => name = next,
                None => return Ok(()),
            }
        }
    }
}

/// Reads one value and everything below it, checking every number, string and
/// member name.
struct AdmissionSeed<'w, 't, 'o, 'de, O> {
    /// The walk this value belongs to.
    walk: &'w AdmissionWalk<'t, 'o, 'de, O>,
}

impl<'de, O: TextObserver<'de>> DeserializeSeed<'de> for AdmissionSeed<'_, '_, '_, 'de, O> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de, O: TextObserver<'de>> Visitor<'de> for AdmissionSeed<'_, '_, '_, 'de, O> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<(), E> {
        self.walk.reached(JsonValueKind::Boolean)
    }

    // A 64-bit integer reaches the visitor as itself rather than as a token,
    // and every one of them lies within the supported range.
    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<(), E> {
        self.walk.reached(JsonValueKind::Number)
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<(), E> {
        self.walk.reached(JsonValueKind::Number)
    }

    fn visit_str<E: DeserializeError>(self, value: &str) -> Result<(), E> {
        self.walk.reached(JsonValueKind::String)?;
        self.walk.check_text(value);
        Ok(())
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<(), E> {
        self.walk.reached(JsonValueKind::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        self.walk.reached(JsonValueKind::Array)?;
        let mut index = 0;
        while self.walk.below(WalkStep::Index(index), || items.next_element_seed(self.walk.seed()))?.is_some() {
            index += 1;
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<(), A::Error> {
        let Some(first) = members.next_key_seed(NameSeed)? else {
            return self.walk.reached(JsonValueKind::Object);
        };
        // The reader's spelling of one number, not an object.
        if MemberName::of(&first) == MemberName::NumberToken {
            self.walk.reached(JsonValueKind::Number)?;
            let token = members.next_value_seed(NameSeed)?;
            return self.walk.check(&token);
        }
        self.walk.reached(JsonValueKind::Object)?;
        self.walk.object(first, members)
    }
}

/// Reads one member name, or the text of a number token, borrowed from the
/// text unless the text spells it with an escape.
#[derive(Clone, Copy, Debug)]
struct NameSeed;

impl<'de> DeserializeSeed<'de> for NameSeed {
    type Value = Cow<'de, str>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Cow<'de, str>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for NameSeed {
    type Value = Cow<'de, str>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a member name")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, name: &'de str) -> Result<Cow<'de, str>, E> {
        Ok(Cow::Borrowed(name))
    }

    fn visit_str<E: DeserializeError>(self, name: &str) -> Result<Cow<'de, str>, E> {
        Ok(Cow::Owned(name.to_owned()))
    }
}
