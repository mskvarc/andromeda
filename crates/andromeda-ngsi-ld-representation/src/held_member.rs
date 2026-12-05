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
//! alone, so it is found by them wherever the member stands. A member the
//! decoding meets with no reading (one the processor read as no value of its
//! core member) is left out, and the first one met is the body's refusal.

use crate::redefining_term::RedefiningTerm;
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError, piece::JsonPiece};
use std::{cell::RefCell, collections::HashMap};

/// A member written under a term redefining a core term, with its value as
/// written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HeldMember {
    /// The term it was written under.
    term: RedefiningTerm,
    /// Its value, as written.
    value: JsonLiteral,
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
    /// The value means under the term what it means under the core term, so
    /// it is read as written in the core member's place.
    AsWritten,
    /// The value means what this value means under the core term, which is
    /// read in the core member's place instead.
    Read(JsonLiteral),
}

impl HeldReading {
    /// The value `member` is delivered as in the core member's place: its
    /// own value read as written, or the value it was read as.
    #[must_use]
    pub const fn delivered<'m>(&'m self, member: &'m HeldMember) -> &'m JsonLiteral {
        match self {
            HeldReading::AsWritten => member.value(),
            HeldReading::Read(read) => read,
        }
    }
}

/// The readings of the held members of one body, and the first member its
/// decoding met with none.
#[derive(Debug, Default)]
pub struct MemberHolding {
    /// The reading of each member the processor read as a value of its core
    /// member, by its term and then by its value.
    readings: HashMap<RedefiningTerm, HashMap<JsonLiteral, HeldReading>>,
    /// The first member the decoding met with no reading, left out of the
    /// body.
    unread: RefCell<Option<HeldMember>>,
}

impl FromIterator<(HeldMember, HeldReading)> for MemberHolding {
    fn from_iter<I: IntoIterator<Item = (HeldMember, HeldReading)>>(readings: I) -> MemberHolding {
        let mut holding = MemberHolding::default();
        readings.into_iter().for_each(|(member, reading)| {
            let (term, value) = member.into_parts();
            holding.readings.entry(term).or_default().insert(value, reading);
        });
        holding
    }
}

impl MemberHolding {
    /// The reading of the member written under `term` holding `value`.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub fn reading_of(&self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<Option<&HeldReading>, JsonLiteralError> {
        let Some(values) = self.readings.get(term) else {
            return Ok(None);
        };
        Ok(values.get(&value.to_literal()?))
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
        held_member::{HeldMember, HeldReading, MemberHolding},
        redefining_term::RedefiningTerm,
    };
    use andromeda_json_literal::JsonLiteral;

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("JSON")
    }

    #[test]
    fn a_member_is_read_as_its_reading_says_whatever_its_spelling() {
        let term = RedefiningTerm::new("exp", "expiresAt");
        let held = HeldMember::new(term.clone(), literal(r#"{"a": 1, "b": 2.0}"#));
        let holding = MemberHolding::from_iter([(held, HeldReading::Read(literal("2")))]);
        let respelled = literal(r#"{"b": 2, "a": 1}"#);
        pretty_assertions::assert_eq!(
            holding.reading_of(&term, respelled.piece()).expect("JSON"),
            Some(&HeldReading::Read(literal("2")))
        );
        let other = RedefiningTerm::new("e", "expiresAt");
        pretty_assertions::assert_eq!(holding.reading_of(&other, respelled.piece()).expect("JSON"), None);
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

    #[test]
    fn a_member_is_delivered_as_written_or_as_it_was_read() {
        let member = HeldMember::new(RedefiningTerm::new("exp", "expiresAt"), literal(r#"["x"]"#));
        pretty_assertions::assert_eq!(HeldReading::AsWritten.delivered(&member), &literal(r#"["x"]"#));
        pretty_assertions::assert_eq!(HeldReading::Read(literal(r#""y""#)).delivered(&member), &literal(r#""y""#));
    }
}
