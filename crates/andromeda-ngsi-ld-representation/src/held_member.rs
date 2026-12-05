//! The members of a body decoded straight into a resource that are written
//! under a term redefining a core term, held while the JSON-LD processor reads
//! them.
//!
//! A body read through the deserializer (a Subscription, a Context Source
//! Registration, a Query, a Snapshot, an `EntityMap` update) holds every member
//! as the typed resource reads it, and the resource has no place for a member
//! as written. A member
//! under a [`RedefiningTerm`] means what JSON-LD 1.1 expansion makes of its
//! value under that term (clause 5.5.7), which the resource's own decoding
//! cannot decide, and deciding it takes the processor, which runs
//! asynchronously. The body is therefore read in rounds: a round that meets
//! such a member with no reading for it holds the member and leaves it out,
//! the processor reads every member held, and the next round reads the body
//! again with those readings. A reading depends on the term and the value
//! alone, so it is found again by them wherever the member stands, and a member
//! that stood inside a value read as written is met, and held, in a later
//! round.

use crate::redefining_term::RedefiningTerm;
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError, piece::JsonPiece};
use std::cell::RefCell;

/// A member written under a term redefining a core term, with its value as
/// written.
#[derive(Debug, Clone, PartialEq)]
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

    /// Whether the member is the one written under `term` holding `value`.
    fn is(&self, term: &RedefiningTerm, value: &JsonLiteral) -> bool {
        self.term == *term && self.value == *value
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

/// The members one round of reading a body holds, and the readings of those
/// an earlier round held.
#[derive(Debug, Default)]
pub struct MemberHolding {
    /// The members earlier rounds held, each with its reading.
    readings: Vec<(HeldMember, HeldReading)>,
    /// The members this round met with no reading, in the order met.
    unread: RefCell<Vec<HeldMember>>,
}

impl MemberHolding {
    /// A round reading the members earlier rounds held as `readings` say.
    #[must_use]
    pub const fn new(readings: Vec<(HeldMember, HeldReading)>) -> MemberHolding {
        MemberHolding {
            readings,
            unread: RefCell::new(Vec::new()),
        }
    }

    /// The reading of the member written under `term` holding `value`, when
    /// an earlier round held it.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub fn reading_of(&self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<Option<&HeldReading>, JsonLiteralError> {
        let value = value.to_literal()?;
        Ok(self.readings.iter().find(|(held, _)| held.is(term, &value)).map(|(_, reading)| reading))
    }

    /// Hold the member written under `term` holding `value`, which no
    /// earlier round read.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub fn hold(&self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<(), JsonLiteralError> {
        let member = HeldMember::new(term.clone(), value.to_literal()?); // clone: the held member outlives the round's borrow of the term
        self.unread.borrow_mut().push(member);
        Ok(())
    }

    /// The readings this round was given, and the members it held, each once,
    /// in the order first met.
    #[must_use]
    pub fn into_parts(self) -> (Vec<(HeldMember, HeldReading)>, Vec<HeldMember>) {
        let first = self.unread.into_inner().into_iter().fold(Vec::new(), |mut first, member| {
            if !first.contains(&member) {
                first.push(member);
            }
            first
        });
        (self.readings, first)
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
    fn a_member_is_read_as_an_earlier_round_read_it_whatever_its_spelling() {
        let term = RedefiningTerm::new("exp", "expiresAt");
        let held = HeldMember::new(term.clone(), literal(r#"{"a": 1, "b": 2.0}"#));
        let holding = MemberHolding::new(vec![(held, HeldReading::Read(literal("2")))]);
        let respelled = literal(r#"{"b": 2, "a": 1}"#);
        pretty_assertions::assert_eq!(
            holding.reading_of(&term, respelled.piece()).expect("JSON"),
            Some(&HeldReading::Read(literal("2")))
        );
        let other = RedefiningTerm::new("e", "expiresAt");
        pretty_assertions::assert_eq!(holding.reading_of(&other, respelled.piece()).expect("JSON"), None);
    }

    #[test]
    fn a_round_hands_back_each_member_it_held_once_in_the_order_met() {
        let first = RedefiningTerm::new("exp", "expiresAt");
        let second = RedefiningTerm::new("wa", "watchedAttributes");
        let holding = MemberHolding::default();
        holding.hold(&first, literal(r#""2030-01-01T00:00:00Z""#).piece()).expect("JSON");
        holding.hold(&second, literal(r#"["speed"]"#).piece()).expect("JSON");
        holding.hold(&first, literal(r#""2030-01-01T00:00:00Z""#).piece()).expect("JSON");
        let (readings, unread) = holding.into_parts();
        pretty_assertions::assert_eq!(readings, Vec::new());
        pretty_assertions::assert_eq!(unread.iter().map(|member| member.term().term().as_str()).collect::<Vec<_>>(), vec!["exp", "wa"]);
    }
}
