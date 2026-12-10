//! The members of an object written under a context that gives some of its
//! terms a container, read without the containers.
//!
//! Compaction writes a member under a term with a container in the shape the
//! container gives (JSON-LD 1.1 section 4.6), and a request is read "according
//! to the @context" (clause 5.5.4), so the data is the same whichever shape
//! wrote it: an array of one under a `@set` term is its one element, an object
//! of one key under a map container is the value under that key, and the
//! members under an alias of `@nest` belong to the object holding it. A map of
//! several keys is the array of its values in written order, the elements of a
//! value that is an array taking its place. Only a member under such a term is
//! held as the slice of text it is, so a document of a context without
//! containers never reaches this reader, unless the reading has the readings
//! of the members written under a term redefining a core term: such a member
//! is held as the slice of text it is and read as the JSON-LD processor read
//! it, or left out where it has no reading ([`MemberHolding`]).

use crate::{
    aliased_deserializer::{
        Place,
        aliased_visitor::AliasedSeed,
        body_reading::BodyReading,
        held_text::{HeldText, HoldSeed, UncontainedMap},
        piece_sequence::PieceSequence,
        unlent_text::UnlentText,
    },
    compact_node::context_reading::ContextReading,
    container_terms::TermContainer,
    core_term_aliases::Standing,
    held_member::{HeldReading, MemberHolding},
    redefining_term::RedefiningTerm,
};
use andromeda_json_literal::{JsonLiteral, piece::JsonString};
use serde::de::{DeserializeSeed, Error as DeserializeError, MapAccess, value::CowStrDeserializer};
use sonic_rs::Deserializer as JsonReader;
use std::{borrow::Cow, cell::Cell, collections::VecDeque};

/// Where the value of the member last named is read from.
#[derive(Debug)]
enum Delivery<'a, 'de> {
    /// The text the members are read from, still to be read.
    Streamed(Standing),
    /// A value already held as the text it is.
    Held(HeldText<'de>, Standing),
    /// The values of a map container, read as the elements of one array.
    Values(Vec<HeldText<'de>>, Standing),
    /// The value the JSON-LD processor read a member written under a
    /// redefining term as, in place of the value written.
    Read(&'a JsonLiteral, Standing),
}

/// A member written under a term, with its value not yet read.
#[derive(Debug, Clone)]
enum Written<'de> {
    /// The value is next in the text the members are read from.
    Streamed,
    /// The value was held when the member it was nested under was.
    Held(HeldText<'de>),
}

/// The members of an object, each read without the container of its term and
/// under the core term its name stands for.
#[derive(Debug)]
pub struct ContainedMembers<'a, 'de, A> {
    /// The members as written.
    members: A,
    /// The aliases and containers each member is read through, and the
    /// position limit of a geometry among them.
    reading: BodyReading<'a>,
    /// The members of the objects written under `@nest` aliases, which come
    /// before the members still to be read from the text.
    nested: VecDeque<(Cow<'de, str>, HeldText<'de>)>,
    /// Where the value of the member last named is read from.
    delivery: Delivery<'a, 'de>,
}

impl<'a, 'de, A> ContainedMembers<'a, 'de, A> {
    /// The `members` of an object, read through `reading`.
    #[must_use]
    pub const fn new(members: A, reading: ContextReading<'a>) -> ContainedMembers<'a, 'de, A> {
        ContainedMembers::of_body(members, BodyReading::new(reading, None))
    }

    /// The `members` of an object of a body read as `reading` reads it.
    pub(crate) const fn of_body(members: A, reading: BodyReading<'a>) -> ContainedMembers<'a, 'de, A> {
        ContainedMembers {
            members,
            reading,
            nested: VecDeque::new(),
            delivery: Delivery::Streamed(Standing::Node),
        }
    }

    /// Put `members`, those of an object written under a `@nest` alias, before
    /// every member still to be read.
    fn nest(&mut self, members: Vec<(Cow<'de, str>, HeldText<'de>)>) {
        members.into_iter().rev().for_each(|member| self.nested.push_front(member));
    }
}

impl<'a, 'de, A: MapAccess<'de>> ContainedMembers<'a, 'de, A> {
    /// The next member written, whichever place it is read from.
    fn next_written(&mut self) -> Result<Option<(Cow<'de, str>, Written<'de>)>, A::Error> {
        if let Some((name, piece)) = self.nested.pop_front() {
            return Ok(Some((name, Written::Held(piece))));
        }
        Ok(self.members.next_key::<JsonString<'de>>()?.map(|JsonString(name)| (name, Written::Streamed)))
    }

    /// The value of a member written as `written`, held as the text it is.
    fn hold(&mut self, written: Written<'de>) -> Result<HeldText<'de>, A::Error> {
        match written {
            Written::Streamed => self.members.next_value_seed(HoldSeed),
            Written::Held(held) => Ok(held),
        }
    }

    /// The value of a member under a term with `container`, read without it:
    /// `None` when the member only stood for the members it nests.
    fn uncontained(&mut self, container: Option<TermContainer>, written: Written<'de>) -> Result<Option<Delivered<'static, 'de>>, A::Error> {
        let Some(container) = container else {
            return Ok(Some(Delivered::Written(written)));
        };
        let held = self.hold(written)?;
        match container {
            TermContainer::Nest => match held.members() {
                Some(members) => {
                    self.nest(members);
                    Ok(None)
                }
                None => Ok(Some(Delivered::Piece(held))),
            },
            TermContainer::Set => Ok(Some(Delivered::Piece(held.single_element().unwrap_or(held)))),
            TermContainer::Map => Ok(Some(uncontained_map(held))),
        }
    }

    /// The value of a member written under a term redefining a core term, as
    /// the JSON-LD processor read it: as written, its `@set` or its map
    /// undone as for a term defining the core term faithfully, or as the value
    /// it was read as; `None` for a member `holding` has no reading of, which
    /// is left out.
    fn held(&mut self, holding: &'a MemberHolding, term: &RedefiningTerm, written: Written<'de>) -> Result<Option<Delivered<'a, 'de>>, A::Error> {
        let held = self.hold(written)?;
        match holding.reading_of(term, held.piece()).map_err(DeserializeError::custom)? {
            Some(HeldReading::AsWritten) => self.uncontained(
                term.container()
                    .filter(|container| matches!(container, TermContainer::Set | TermContainer::Map)),
                Written::Held(held),
            ),
            Some(HeldReading::Read(read)) => Ok(Some(Delivered::Read(read))),
            None => {
                self.reading.context().leave_out(term, held.piece()).map_err(DeserializeError::custom)?;
                Ok(None)
            }
        }
    }
}

/// What the value of a member is read as, once its container is undone.
#[derive(Debug)]
enum Delivered<'a, 'de> {
    /// The value as it was written.
    Written(Written<'de>),
    /// The value, held as the text it is.
    Piece(HeldText<'de>),
    /// The values of a map of several keys, the elements of one array.
    Values(Vec<HeldText<'de>>),
    /// The value the JSON-LD processor read a member written under a
    /// redefining term as.
    Read(&'a JsonLiteral),
}

/// The value of a member under a map container, read without it.
fn uncontained_map(held: HeldText<'_>) -> Delivered<'static, '_> {
    match held.map_values() {
        UncontainedMap::One(value) => Delivered::Piece(value),
        UncontainedMap::Several(values) => Delivered::Values(values),
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ContainedMembers<'_, 'de, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        loop {
            let Some((written, value)) = self.next_written()? else {
                return Ok(None);
            };
            let delivered = match (
                self.reading.context().member_holding(),
                self.reading.context().aliases().redefining_term(&written),
            ) {
                (Some(holding), Some(term)) => self.held(holding, term, value)?,
                (None, None | Some(_)) | (Some(_), None) => self.uncontained(self.reading.context().container_of(&written), value)?,
            };
            let Some(delivered) = delivered else {
                continue;
            };
            let standing = Cell::new(Standing::Node);
            let name = Place::Name(&standing).read(self.reading.context(), written);
            self.delivery = match delivered {
                Delivered::Written(Written::Streamed) => Delivery::Streamed(standing.get()),
                Delivered::Written(Written::Held(held)) | Delivered::Piece(held) => Delivery::Held(held, standing.get()),
                Delivered::Values(pieces) => Delivery::Values(pieces, standing.get()),
                Delivered::Read(read) => Delivery::Read(read, standing.get()),
            };
            return seed.deserialize(CowStrDeserializer::new(name)).map(Some);
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        match &self.delivery {
            Delivery::Streamed(standing) => self.members.next_value_seed(AliasedSeed::new(seed, self.reading, Place::Value(*standing))),
            Delivery::Held(held, standing) => held
                .deserialized_by(AliasedSeed::new(seed, self.reading, Place::Value(*standing)))
                .map_err(DeserializeError::custom),
            Delivery::Values(values, standing) => AliasedSeed::new(seed, self.reading, Place::Value(*standing))
                .deserialize(PieceSequence::new(values))
                .map_err(DeserializeError::custom),
            // Read without lending, since the value lives in the holding
            // rather than in the body being read.
            Delivery::Read(read, standing) => AliasedSeed::new(seed, self.reading, Place::Value(*standing))
                .deserialize(UnlentText::new(&mut JsonReader::from_str(read.text())))
                .map_err(DeserializeError::custom),
        }
    }
}
