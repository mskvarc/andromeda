//! Where one admission walk keeps what it refuses, and whom it tells what it
//! reads.
//!
//! A walk over a whole text keeps the first refusal of the text, located from
//! its root, and tells one observer of everything. A walk over the items of a
//! root array keeps the first refusal inside each item for that item, located
//! within it as a walk over the item alone locates it, and tells an observer
//! of each item what it reads of that item, from the item's own root. A
//! syntax error, the nesting limit and the value limit stop the walk in either
//! scope, so they are the text's.

use crate::{
    held_text::UnholdableCharacter,
    json_value::{
        json_pointer::JsonPointer,
        json_tokens::JsonTokens,
        text_admission::{JsonNumberPathError, JsonTextRefusal, TextSite},
        text_observer::{ItemsObserver, JsonValueKind, MemberValue, TextLocation, TextObserver, WalkStep},
    },
};

/// A refusal a walk met, located as its scope locates it.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// A number outside the supported range.
    Number(JsonNumberPathError),
    /// A string the broker cannot hold, at this location.
    Unholdable(JsonPointer, TextSite, UnholdableCharacter),
    /// A member named twice in its object, at this location.
    DuplicateMember(JsonPointer),
}

impl From<Refusal> for JsonTextRefusal {
    fn from(refusal: Refusal) -> JsonTextRefusal {
        match refusal {
            Refusal::Number(refused) => JsonTextRefusal::OutOfRange(refused),
            Refusal::Unholdable(path, site, source) => JsonTextRefusal::Unholdable { path, site, source },
            Refusal::DuplicateMember(path) => JsonTextRefusal::DuplicateMember { path },
        }
    }
}

/// The outcome a kept refusal makes.
fn outcome(refused: Option<Refusal>) -> Result<(), JsonTextRefusal> {
    refused.map_or(Ok(()), |refusal| Err(refusal.into()))
}

/// What a walk tells the scope it walks in. Every location is the walk's
/// own, from the root of the text.
pub(crate) trait RefusalScope<'de> {
    /// The location `path` as the scope locates its reads and refusals.
    fn located<'p>(&self, path: &'p [WalkStep<'de>]) -> TextLocation<'p, 'de>;

    /// A value of `kind` begins at `path`, its text at `start`.
    fn value(&mut self, path: &[WalkStep<'de>], kind: JsonValueKind, start: usize);

    /// The object at `object` names its next member `name`; how its value is
    /// read.
    fn member(&mut self, object: &[WalkStep<'de>], name: &str) -> MemberValue;

    /// The value of the member `name` of the object at `object`, asked for as
    /// written.
    fn captured(&mut self, object: &[WalkStep<'de>], name: &str, written: &'de str);

    /// The value at `path` is read to its end, its last token the last one
    /// `tokens` read.
    ///
    /// # Errors
    ///
    /// Returns the token reader's error for a span it did not read, which a
    /// value it just read never is.
    fn completed(&mut self, path: &[WalkStep<'de>], tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error>;

    /// Whether a refusal stands where the walk is, so no later one is looked
    /// for there.
    fn refused(&self) -> bool;

    /// Keep `refusal` where the walk is, unless one stands.
    fn refuse(&mut self, refusal: Refusal);
}

/// The scope of a walk over a whole text.
pub(crate) struct TextScope<'o, O> {
    /// The reader told of what the walk reads.
    observer: &'o mut O,
    /// The first refusal met.
    refused: Option<Refusal>,
}

impl<'o, O> TextScope<'o, O> {
    /// A scope telling `observer`, holding no refusal.
    pub(crate) const fn new(observer: &'o mut O) -> TextScope<'o, O> {
        TextScope { observer, refused: None }
    }

    /// The first refusal the walk met in the text.
    ///
    /// # Errors
    ///
    /// Returns that refusal.
    pub(crate) fn outcome(self) -> Result<(), JsonTextRefusal> {
        outcome(self.refused)
    }
}

impl<'de, O: TextObserver<'de>> RefusalScope<'de> for TextScope<'_, O> {
    fn located<'p>(&self, path: &'p [WalkStep<'de>]) -> TextLocation<'p, 'de> {
        TextLocation::new(path)
    }

    fn value(&mut self, path: &[WalkStep<'de>], kind: JsonValueKind, _start: usize) {
        self.observer.value(TextLocation::new(path), kind);
    }

    fn member(&mut self, object: &[WalkStep<'de>], name: &str) -> MemberValue {
        self.observer.member(TextLocation::new(object), name)
    }

    fn captured(&mut self, object: &[WalkStep<'de>], name: &str, written: &'de str) {
        self.observer.captured(TextLocation::new(object), name, written);
    }

    fn completed(&mut self, _path: &[WalkStep<'de>], _tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error> {
        Ok(())
    }

    fn refused(&self) -> bool {
        self.refused.is_some()
    }

    fn refuse(&mut self, refusal: Refusal) {
        if self.refused.is_none() {
            self.refused = Some(refusal);
        }
    }
}

/// An item of a root array being walked.
struct OpenItem<I> {
    /// The reader told of what the walk reads of the item.
    observer: I,
    /// Where the item's text starts.
    start: usize,
}

/// The scope of a walk over the items of a root array.
///
/// A root that is no array has no item: nothing below it is told, and a
/// refusal inside it is dropped, since the reader refuses the text for its
/// shape.
pub(crate) struct ItemScope<'o, 'de, O: ItemsObserver<'de>> {
    /// The reader told of the root and of each item.
    observer: &'o mut O,
    /// Whether the root is an array, once the walk reached it.
    root: Root,
    /// The item being walked.
    item: Option<OpenItem<O::Item>>,
    /// The first refusal met in the item being walked, or below a root that
    /// is no array.
    refused: Option<Refusal>,
}

/// What the root of a text walked item by item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Root {
    /// Not reached yet, or no array.
    NoItems,
    /// An array, whose elements are the items.
    Items,
}

impl<'o, 'de, O: ItemsObserver<'de>> ItemScope<'o, 'de, O> {
    /// A scope telling `observer`, before the root.
    pub(crate) const fn new(observer: &'o mut O) -> ItemScope<'o, 'de, O> {
        ItemScope {
            observer,
            root: Root::NoItems,
            item: None,
            refused: None,
        }
    }
}

impl<'de, O: ItemsObserver<'de>> RefusalScope<'de> for ItemScope<'_, 'de, O> {
    fn located<'p>(&self, path: &'p [WalkStep<'de>]) -> TextLocation<'p, 'de> {
        match (&self.item, path.split_first()) {
            (Some(_), Some((_, within))) => TextLocation::new(within),
            (Some(_), None) | (None, Some(_) | None) => TextLocation::new(path),
        }
    }

    fn value(&mut self, path: &[WalkStep<'de>], kind: JsonValueKind, start: usize) {
        let Some((_, within)) = path.split_first() else {
            self.observer.root(kind);
            self.root = match kind {
                JsonValueKind::Array => Root::Items,
                JsonValueKind::Null | JsonValueKind::Boolean | JsonValueKind::Number | JsonValueKind::String | JsonValueKind::Object => Root::NoItems,
            };
            return;
        };
        if within.is_empty() && self.root == Root::Items {
            self.item = Some(OpenItem {
                observer: self.observer.item(),
                start,
            });
        }
        if let Some(item) = &mut self.item {
            item.observer.value(TextLocation::new(within), kind);
        }
    }

    fn member(&mut self, object: &[WalkStep<'de>], name: &str) -> MemberValue {
        match (&mut self.item, object.split_first()) {
            (Some(item), Some((_, within))) => item.observer.member(TextLocation::new(within), name),
            (Some(_), None) | (None, Some(_) | None) => MemberValue::Walked,
        }
    }

    fn captured(&mut self, object: &[WalkStep<'de>], name: &str, written: &'de str) {
        if let (Some(item), Some((_, within))) = (&mut self.item, object.split_first()) {
            item.observer.captured(TextLocation::new(within), name, written);
        }
    }

    fn completed(&mut self, path: &[WalkStep<'de>], tokens: &JsonTokens<'de>) -> Result<(), sonic_rs::Error> {
        if let [_] = path
            && let Some(OpenItem { observer, start }) = self.item.take()
        {
            let written = tokens.written_since(start)?;
            self.observer.closed(observer, written, outcome(self.refused.take()));
        }
        Ok(())
    }

    fn refused(&self) -> bool {
        self.refused.is_some()
    }

    fn refuse(&mut self, refusal: Refusal) {
        if self.refused.is_none() {
            self.refused = Some(refusal);
        }
    }
}
