//! What a reader of a request text learns in the pass that admits it.
//!
//! A request text is admitted by one streaming walk
//! ([`text_admission`](crate::json_value::text_admission)), and every other
//! reader that needs something of the text before it is decoded (the top-level
//! members a body's rules ask about, a `@context` embedded where none may
//! stand) learns it from that same walk instead of reading the text again. A
//! [`TextObserver`] is told of every value the walk reaches and of every member
//! name, and may ask for the value of a member as written, which the walk
//! walks like any other and then hands over as the text it was written as.
//!
//! A text whose root is an array of documents (the body of a batch) is walked
//! once for all of them: an [`ItemsObserver`] hands each item to a
//! [`TextObserver`] of its own, which learns of the item what a walk over the
//! item alone would tell it.

use crate::json_value::{
    json_pointer::{JsonPointer, PathSegment},
    text_admission::JsonTextRefusal,
};
use std::borrow::Cow;

/// What kind of JSON value a walk reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonValueKind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean,
    /// A number, whatever its spelling.
    Number,
    /// A string.
    String,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// How the walk reads the value of a member a [`TextObserver`] was told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberValue {
    /// Walked like every other value.
    Walked,
    /// Walked, then handed to [`TextObserver::captured`] as written.
    Captured,
}

/// One step of the walk's location, the member name borrowed from the text
/// unless the text spells it with an escape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WalkStep<'de> {
    /// The member of an object with this name.
    Member(Cow<'de, str>),
    /// The element of an array at this index.
    Index(usize),
}

/// Where in a text the walk stands: the steps from the root down.
#[derive(Clone, Copy, Debug)]
pub struct TextLocation<'w, 'de>(&'w [WalkStep<'de>]);

impl<'w, 'de> TextLocation<'w, 'de> {
    /// The location the `steps` spell.
    pub(crate) const fn new(steps: &'w [WalkStep<'de>]) -> TextLocation<'w, 'de> {
        TextLocation(steps)
    }

    /// How many steps below the root the location stands.
    #[must_use]
    pub const fn depth(&self) -> usize {
        self.0.len()
    }

    /// The steps from the root down.
    pub fn segments(&self) -> impl Iterator<Item = PathSegment<'_>> {
        self.0.iter().map(|step| match step {
            WalkStep::Member(name) => PathSegment::Member(name),
            WalkStep::Index(index) => PathSegment::Index(*index),
        })
    }

    /// The RFC 6901 pointer to the location.
    #[must_use]
    pub fn pointer(&self) -> JsonPointer {
        JsonPointer::from_walk(&self.segments().collect::<Vec<_>>())
    }
}

/// A reader that learns what it needs of a text from the walk that admits it.
///
/// The walk tells it of each value before reading what the value holds, and of
/// each member name of an object, in document order. A text the walk refuses
/// is still walked to its end, so an observer has seen all of a text whose
/// refusal is recorded rather than a fault of the reader.
pub trait TextObserver<'de> {
    /// A value of `kind` stands at `location`.
    fn value(&mut self, location: TextLocation<'_, 'de>, kind: JsonValueKind);

    /// The object at `object` names the member `name`; how its value is read.
    fn member(&mut self, object: TextLocation<'_, 'de>, name: &str) -> MemberValue;

    /// The value of the member `name` of the object at `object`, which
    /// [`TextObserver::member`] asked for, as written: the text of one JSON
    /// value, without the whitespace around it, borrowed from the text. It is
    /// told once the walk has read the value and everything it holds, and
    /// the value is one well-formed JSON value however the text goes on.
    fn captured(&mut self, object: TextLocation<'_, 'de>, name: &str, written: &'de str);
}

/// A reader of the items of a text whose root is an array, which learns of
/// each item what a [`TextObserver`] of the item alone would learn, from the
/// one walk that admits the whole text.
///
/// The walk tells it of the root, then, for each item in document order,
/// hands what it reads of the item to an observer of that item, located from
/// the item's own root, and tells it once the item is read to its end of the
/// item's text and of the first refusal inside it. A root that is no array
/// has no item, and nothing below it is told.
pub trait ItemsObserver<'de> {
    /// The observer of one item.
    type Item: TextObserver<'de>;

    /// The root of the text is a value of `kind`.
    fn root(&mut self, kind: JsonValueKind);

    /// The next item of the root array begins: the observer told of it.
    fn item(&mut self) -> Self::Item;

    /// The item `item` observed is read to its end. `written` is its text as
    /// written, without the whitespace around it, borrowed from the text, and
    /// `outcome` the first refusal inside it, located within it, which is
    /// never [`JsonTextRefusal::Syntax`].
    fn closed(&mut self, item: Self::Item, written: &'de str, outcome: Result<(), JsonTextRefusal>);
}

/// No observer: the walk admits the text and nothing more.
impl<'de> TextObserver<'de> for () {
    fn value(&mut self, _location: TextLocation<'_, 'de>, _kind: JsonValueKind) {}

    fn member(&mut self, _object: TextLocation<'_, 'de>, _name: &str) -> MemberValue {
        MemberValue::Walked
    }

    fn captured(&mut self, _object: TextLocation<'_, 'de>, _name: &str, _written: &'de str) {}
}

#[cfg(test)]
mod tests {
    use crate::json_value::{
        json_pointer::PathSegment,
        text_observer::{TextLocation, WalkStep},
    };
    use std::borrow::Cow;

    #[test]
    fn a_location_spells_its_steps_and_its_pointer() {
        let steps = [
            WalkStep::Member(Cow::Borrowed("a/b")),
            WalkStep::Index(2),
            WalkStep::Member(Cow::Owned("c~".to_owned())),
        ];
        let location = TextLocation::new(&steps);
        pretty_assertions::assert_eq!(location.depth(), 3);
        pretty_assertions::assert_eq!(
            location.segments().collect::<Vec<_>>(),
            vec![PathSegment::Member("a/b"), PathSegment::Index(2), PathSegment::Member("c~")]
        );
        pretty_assertions::assert_eq!(location.pointer().to_string(), "/a~1b/2/c~0");
        pretty_assertions::assert_eq!(TextLocation::new(&[]).pointer().to_string(), "/");
    }
}
