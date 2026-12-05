//! The members of a body decoded straight into a resource that are written
//! under a term redefining a core term, and the readings the JSON-LD processor
//! gave them before the body was decoded.
//!
//! A body read through the deserializer (a Subscription, a Context Source
//! Registration, a Query, a Snapshot, an `EntityMap` update) holds every member
//! as the typed resource reads it, and the resource has no place for a member
//! as written. A member under a [`RedefiningTerm`] means what JSON-LD 1.1
//! expansion makes of its value under that term (clause 5.5.7), which the
//! resource's own decoding cannot decide, and deciding it takes the processor,
//! which runs asynchronously. Every such member is therefore found in the text
//! ([`held_member_scan`](crate::held_member_scan)) and read by the processor
//! first, and the body is decoded once, each member read in the core member's
//! place as its reading says. A reading depends on the term and the value
//! alone, so it is found by them wherever the member stands: by the term and
//! the canonical text of the value, compared byte for byte, which the scan and
//! the decoding both write alike for one member, since canonical text is
//! written level by level from the text's own slices and writes itself again
//! unchanged. A member the decoding meets with no reading (one the processor
//! read as no value of its core member) is left out, and the first one met is
//! the body's refusal.

use crate::{
    container_terms::{MapValues, TermContainer, map_values},
    redefining_term::RedefiningTerm,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError, piece::JsonPiece};
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{Hash, Hasher},
};

/// A member written under a term redefining a core term, with its value as
/// written.
///
/// Two members are one when written under one term with one canonical text,
/// byte for byte: a value spelled with its members in another order is
/// another member, read on its own.
#[derive(Debug, Clone)]
pub struct HeldMember {
    /// The term it was written under.
    term: RedefiningTerm,
    /// Its value, as written.
    value: JsonLiteral,
}

// Hand-written: a member is the term and the canonical text of its value
// compared byte for byte, so finding one costs the length of its text; a derive
// would compare the values as JSON values, whose numbers compare by
// arithmetic.
impl PartialEq for HeldMember {
    fn eq(&self, other: &HeldMember) -> bool {
        self.term == other.term && self.value.text() == other.value.text()
    }
}

impl Eq for HeldMember {}

// Hand-written: the hash covers what the equality above compares, the term
// and the canonical text.
impl Hash for HeldMember {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.term.hash(state);
        self.value.text().hash(state);
    }
}

impl HeldMember {
    /// The member written under `term` holding `value`.
    #[must_use]
    pub const fn new(term: RedefiningTerm, value: JsonLiteral) -> HeldMember {
        HeldMember { term, value }
    }

    /// The term the member was written under.
    #[must_use]
    pub const fn term(&self) -> &RedefiningTerm {
        &self.term
    }

    /// The member's value, as written.
    #[must_use]
    pub const fn value(&self) -> &JsonLiteral {
        &self.value
    }

    /// The term and the value.
    #[must_use]
    pub fn into_parts(self) -> (RedefiningTerm, JsonLiteral) {
        (self.term, self.value)
    }
}

/// What the JSON-LD processor read a held member as.
#[derive(Debug, Clone, PartialEq)]
pub enum HeldReading {
    /// The value means under the term what it means under the core term once
    /// the term's container is undone as for a term defining the core term
    /// faithfully, so it is read as written in the core member's place: an
    /// array of one under a `@set` term as its element, a map as its values.
    AsWritten,
    /// The value means what this value, a scalar or an array of scalars,
    /// means under the core term, which is read in the core member's place
    /// instead.
    Read(JsonLiteral),
}

impl HeldReading {
    /// The values `member` is delivered as in the core member's place, as
    /// the decoding reads them: its own value read as written, the values of
    /// a map in place of the map, or the value it was read as. An array under
    /// a `@set` term is delivered whole, its one element standing in it.
    #[must_use]
    pub fn delivered<'m>(&'m self, member: &'m HeldMember) -> Vec<JsonPiece<'m>> {
        match (self, member.term().container()) {
            (HeldReading::AsWritten, Some(TermContainer::Map)) => match map_values(member.value().piece()) {
                MapValues::AsWritten(value) | MapValues::One(value) => vec![value],
                MapValues::Several(values) => values,
            },
            (HeldReading::AsWritten, Some(TermContainer::Set | TermContainer::Nest) | None) => vec![member.value().piece()],
            (HeldReading::Read(read), Some(_) | None) => vec![read.piece()],
        }
    }
}

/// The readings of the held members of one body, and the first member its
/// decoding met with none.
#[derive(Debug, Default)]
pub struct MemberHolding {
    /// The reading of each member the processor read as a value of its core
    /// member.
    readings: HashMap<HeldMember, HeldReading>,
    /// The first member the decoding met with no reading, left out of the
    /// body.
    unread: RefCell<Option<HeldMember>>,
}

impl FromIterator<(HeldMember, HeldReading)> for MemberHolding {
    fn from_iter<I: IntoIterator<Item = (HeldMember, HeldReading)>>(readings: I) -> MemberHolding {
        MemberHolding {
            readings: readings.into_iter().collect(),
            unread: RefCell::default(),
        }
    }
}

impl MemberHolding {
    /// The reading of the member written under `term` holding `value`.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub fn reading_of(&self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<Option<&HeldReading>, JsonLiteralError> {
        // clone: the key owns its term, as every member the holding keeps does
        let member = HeldMember::new(term.clone(), value.to_literal()?);
        Ok(self.readings.get(&member))
    }

    /// Note that the decoding met the member written under `term` holding
    /// `value` with no reading and left it out: the first such member is the
    /// body's refusal.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub fn leave_out(&self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<(), JsonLiteralError> {
        let mut unread = self.unread.borrow_mut();
        if unread.is_none() {
            // clone: the member outlives the decoding's borrow of the term
            *unread = Some(HeldMember::new(term.clone(), value.to_literal()?));
        }
        Ok(())
    }

    /// The first member the decoding met with no reading, if it met one.
    #[must_use]
    pub fn into_unread(self) -> Option<HeldMember> {
        self.unread.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        container_terms::TermContainer,
        held_member::{HeldMember, HeldReading, MemberHolding},
        redefining_term::RedefiningTerm,
    };
    use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
    use serde_json::value::RawValue;
    use std::{
        collections::HashSet,
        hash::{BuildHasher, RandomState},
    };

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("JSON")
    }

    /// The decoding meets a member as the text the client wrote, whitespace
    /// and number spellings included, and finds its reading by the canonical
    /// text admission writes of it; the same members in another order are
    /// another text.
    #[test]
    fn a_member_is_read_by_the_canonical_text_of_its_value() {
        let term = RedefiningTerm::new("exp", "expiresAt");
        let held = HeldMember::new(term.clone(), literal(r#"{"a": 1, "b": 2.0}"#));
        let holding = MemberHolding::from_iter([(held, HeldReading::Read(literal("2")))]);
        let written = RawValue::from_string(r#"{ "a" : 1e0 , "b" : 20e-1 }"#.to_owned()).expect("JSON");
        pretty_assertions::assert_eq!(
            holding.reading_of(&term, JsonPiece::new(&written)).expect("JSON"),
            Some(&HeldReading::Read(literal("2")))
        );
        pretty_assertions::assert_eq!(holding.reading_of(&term, literal(r#"{"b": 2, "a": 1}"#).piece()).expect("JSON"), None);
        let other = RedefiningTerm::new("e", "expiresAt");
        pretty_assertions::assert_eq!(holding.reading_of(&other, JsonPiece::new(&written)).expect("JSON"), None);
    }

    /// Numbers spelling the same digits with the decimal point elsewhere are
    /// distinct values, so they are distinct members that hash apart.
    #[test]
    fn numbers_of_the_same_digits_are_distinct_members_hashed_apart() {
        let term = RedefiningTerm::new("v", "value");
        let state = RandomState::new();
        let members = ["1", "0.1", "0.0001", "1e-5", "10", "11", "1.1"].map(|text| HeldMember::new(term.clone(), literal(text)));
        let hashes = members.iter().map(|member| state.hash_one(member)).collect::<HashSet<_>>();
        pretty_assertions::assert_eq!(hashes.len(), members.len());
        assert!(
            members
                .iter()
                .enumerate()
                .all(|(index, member)| members.iter().position(|other| other == member) == Some(index))
        );
    }

    #[test]
    fn a_decoding_answers_for_the_first_member_it_left_out() {
        let first = RedefiningTerm::new("exp", "expiresAt");
        let second = RedefiningTerm::new("wa", "watchedAttributes");
        let holding = MemberHolding::default();
        holding.leave_out(&first, literal(r#""2030-01-01T00:00:00Z""#).piece()).expect("JSON");
        holding.leave_out(&second, literal(r#"["speed"]"#).piece()).expect("JSON");
        pretty_assertions::assert_eq!(holding.into_unread(), Some(HeldMember::new(first, literal(r#""2030-01-01T00:00:00Z""#))));
    }

    /// The texts of `pieces`.
    fn texts<'p>(pieces: &[JsonPiece<'p>]) -> Vec<&'p str> {
        pieces.iter().map(|piece| piece.text()).collect()
    }

    #[test]
    fn a_member_is_delivered_as_written_or_as_it_was_read() {
        let member = HeldMember::new(RedefiningTerm::new("exp", "expiresAt"), literal(r#"["x"]"#));
        pretty_assertions::assert_eq!(texts(&HeldReading::AsWritten.delivered(&member)), vec![r#"["x"]"#]);
        let read = HeldReading::Read(literal(r#""y""#));
        pretty_assertions::assert_eq!(texts(&read.delivered(&member)), vec![r#""y""#]);
    }

    /// A map read as written is delivered as the values its keys hold, the
    /// elements of a value that is an array taking its place.
    #[test]
    fn a_map_read_as_written_is_delivered_as_its_values() {
        let term = RedefiningTerm::new("notif", "notification").within(TermContainer::Map);
        let one = HeldMember::new(term.clone(), literal(r#"{"@none": {"format": "keyValues"}}"#));
        pretty_assertions::assert_eq!(texts(&HeldReading::AsWritten.delivered(&one)), vec![r#"{"format":"keyValues"}"#]);
        let several = HeldMember::new(term, literal(r#"{"a": [1, 2], "b": 3}"#));
        pretty_assertions::assert_eq!(texts(&HeldReading::AsWritten.delivered(&several)), vec!["1", "2", "3"]);
    }
}
