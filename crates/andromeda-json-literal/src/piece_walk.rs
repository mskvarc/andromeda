//! The elements of an array piece and the members of an object piece, each
//! read from the text as it is taken.
//!
//! Collecting the children of a value before handing them over costs memory
//! per child whatever the reader does with them, so a reader that stops
//! recording children past a limit would still pay for every child written.
//! A walk here reads the next child from the text only when it is asked for
//! and holds one child at a time; a second walk over the same piece reads the
//! text again.
//!
//! The text of a piece is JSON already: a walk over text that stops being
//! JSON ends where it stops, handing over the children read before.

use crate::piece::{JsonKind, JsonPiece};
use derive_more::Debug;
use sonic_rs::{
    Read,
    parser::{Parser, Reference},
};
use std::borrow::Cow;

/// The elements of an array piece, in order, each read as it is taken.
#[derive(Debug)]
pub struct PieceElements<'a> {
    /// The reader inside the array, or `None` once the walk has ended.
    #[debug(skip)]
    level: Option<Level<'a>>,
}

impl<'a> PieceElements<'a> {
    /// The elements of `piece`; none when it is no array.
    #[must_use]
    pub fn of(piece: JsonPiece<'a>) -> PieceElements<'a> {
        PieceElements {
            level: Level::opened(piece, JsonKind::Array),
        }
    }
}

impl<'a> Iterator for PieceElements<'a> {
    type Item = JsonPiece<'a>;

    fn next(&mut self) -> Option<JsonPiece<'a>> {
        let element = self.level.as_mut()?.next_element();
        if element.is_none() {
            self.level = None;
        }
        element
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self.level {
            Some(_) => (0, None),
            None => (0, Some(0)),
        }
    }
}

/// The members of an object piece, in written order, each read as it is
/// taken: its name unescaped, borrowed from the text unless written with an
/// escape, and its value a piece of the text.
#[derive(Debug)]
pub struct PieceMembers<'a> {
    /// The reader inside the object, or `None` once the walk has ended.
    #[debug(skip)]
    level: Option<Level<'a>>,
}

impl<'a> PieceMembers<'a> {
    /// The members of `piece`; none when it is no object.
    #[must_use]
    pub fn of(piece: JsonPiece<'a>) -> PieceMembers<'a> {
        PieceMembers {
            level: Level::opened(piece, JsonKind::Object),
        }
    }
}

impl<'a> Iterator for PieceMembers<'a> {
    type Item = (Cow<'a, str>, JsonPiece<'a>);

    fn next(&mut self) -> Option<(Cow<'a, str>, JsonPiece<'a>)> {
        let member = self.level.as_mut()?.next_member();
        if member.is_none() {
            self.level = None;
        }
        member
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self.level {
            Some(_) => (0, None),
            None => (0, Some(0)),
        }
    }
}

/// The reader of one array or object, past its opening: each child is
/// skipped over as a whole, at any depth, the way a collecting read takes it.
struct Level<'a> {
    /// The text of the container.
    text: &'a str,
    /// The parser over the text, at the next child or the separator before it.
    parser: Parser<Read<'a>>,
    /// Where a member name written with an escape is unescaped.
    scratch: Vec<u8>,
    /// Whether a child was read, so a separator comes before the next.
    started: bool,
}

impl<'a> Level<'a> {
    /// The reader of `piece` past the opening of its container, when the
    /// piece is the container `kind` names.
    fn opened(piece: JsonPiece<'a>, kind: JsonKind) -> Option<Level<'a>> {
        if piece.kind() != kind {
            return None;
        }
        let text = piece.text();
        let mut parser = Parser::new(Read::from(text));
        let opening = match kind {
            JsonKind::Array => b'[',
            JsonKind::Object => b'{',
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String => return None,
        };
        (parser.skip_space() == Some(opening)).then(|| Level {
            text,
            parser,
            scratch: Vec::new(),
            started: false,
        })
    }

    /// The next element of the array, or `None` at its end.
    fn next_element(&mut self) -> Option<JsonPiece<'a>> {
        if self.started {
            (self.parser.skip_space()? == b',').then_some(())?;
        } else {
            self.started = true;
            (self.parser.skip_space_peek()? != b']').then_some(())?;
        }
        self.value()
    }

    /// The name and the value of the next member of the object, or `None` at
    /// its end.
    fn next_member(&mut self) -> Option<(Cow<'a, str>, JsonPiece<'a>)> {
        if self.started {
            (self.parser.skip_space()? == b',').then_some(())?;
        }
        self.started = true;
        (self.parser.skip_space()? == b'"').then_some(())?;
        let name = match self.parser.parse_str(&mut self.scratch).ok()? {
            Reference::Borrowed(name) => Cow::Borrowed(name),
            Reference::Copied(name) => Cow::Owned(name.to_owned()),
        };
        (self.parser.skip_space()? == b':').then_some(())?;
        Some((name, self.value()?))
    }

    /// The next value as written, skipped over whole.
    fn value(&mut self) -> Option<JsonPiece<'a>> {
        let (written, _) = self.parser.skip_one(true).ok()?;
        let end = self.parser.offset();
        self.text.get(end.checked_sub(written.len())?..end).map(JsonPiece::new)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        piece::JsonPiece,
        piece_walk::{PieceElements, PieceMembers},
    };

    const OBJECT: &str = r#"{"a":1,"bA":[1,{"c":[]}],"d":"x\"y","e":{"f":null}}"#;

    #[test]
    fn a_walk_hands_over_the_members_a_collecting_read_finds() {
        let piece = JsonPiece::new(OBJECT);
        let walked: Vec<_> = PieceMembers::of(piece).map(|(name, value)| (name, value.text())).collect();
        let collected: Vec<_> = piece
            .members()
            .expect("an object")
            .into_iter()
            .map(|(name, value)| (name, value.text()))
            .collect();
        pretty_assertions::assert_eq!(walked, collected);
        pretty_assertions::assert_eq!(walked[1].0, "bA");
    }

    #[test]
    fn a_walk_hands_over_the_elements_a_collecting_read_finds() {
        let piece = JsonPiece::new(r#" [ 1 , "a" , [ 2 , [ ] ] , { "b" : { } } , null , -0.5e3 ] "#.trim());
        let walked: Vec<_> = PieceElements::of(piece).map(JsonPiece::text).collect();
        let collected: Vec<_> = piece.elements().expect("an array").into_iter().map(JsonPiece::text).collect();
        pretty_assertions::assert_eq!(walked, collected);
    }

    #[test]
    fn a_walk_over_an_empty_container_hands_over_nothing() {
        assert_eq!(PieceElements::of(JsonPiece::new("[]")).count(), 0);
        assert_eq!(PieceMembers::of(JsonPiece::new("{ }")).count(), 0);
    }

    #[test]
    fn a_walk_over_another_kind_of_value_hands_over_nothing() {
        for text in ["1", "\"[1]\"", "null", "true"] {
            assert_eq!(PieceElements::of(JsonPiece::new(text)).count(), 0, "{text}");
            assert_eq!(PieceMembers::of(JsonPiece::new(text)).count(), 0, "{text}");
        }
        assert_eq!(PieceElements::of(JsonPiece::new(OBJECT)).count(), 0);
        assert_eq!(PieceMembers::of(JsonPiece::new("[1]")).count(), 0);
    }

    #[test]
    fn a_walk_over_text_that_stops_being_json_ends_where_it_stops() {
        let walked: Vec<_> = PieceElements::of(JsonPiece::new("[1,2,}")).map(JsonPiece::text).collect();
        pretty_assertions::assert_eq!(walked, ["1", "2"]);
    }

    #[test]
    fn a_walk_reads_children_nested_at_any_depth_whole() {
        let deep = format!("{}{}", "[".repeat(300), "]".repeat(300));
        let text = format!("[1,{deep}]");
        let walked: Vec<_> = PieceElements::of(JsonPiece::new(&text)).map(JsonPiece::text).collect();
        pretty_assertions::assert_eq!(walked, ["1", deep.as_str()]);
    }

    #[test]
    fn a_walk_taken_again_reads_the_same_children() {
        let piece = JsonPiece::new(OBJECT);
        assert_eq!(PieceMembers::of(piece).count(), PieceMembers::of(piece).count());
    }
}
