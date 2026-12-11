//! Reading a member of a body decoded straight into a resource that is written
//! under a term redefining a core term, as the JSON-LD processor expands it.
//!
//! Clause 5.5.7 has every term of a request mean what the request's `@context`
//! expands it to. A Subscription, a Context Source Registration, a Query, a
//! Snapshot or an `EntityMap` update holds each member as its typed resource
//! reads it, under the core term, so a member written under a redefining term
//! is read in the core member's place as the value its expansion gives the
//! core member, or refused where the expansion gives it no value the core
//! member holds. The processor decides the meaning; this reads it back:
//!
//! - The member and the value a reader takes from it for a term defining the
//!   core term faithfully, written under the core term, expand alike: the term
//!   changes nothing for this value (a type mapping on an object, an absolute
//!   IRI under `@id` where the core term has `@vocab`, a map container keyed
//!   `@none`, which JSON-LD 1.1 API Expansion Algorithm step 13.8.3.7 gives no
//!   index), and that value is read.
//! - The core term expands a value to node references (`@id`, `@vocab`): each
//!   expanded value must be a node reference to an absolute IRI, read as that
//!   IRI. A relative reference names nothing the core member can hold.
//! - The core term expands a value to value objects: each expanded value must
//!   be a value object, read as its scalar, whatever its datatype, language or
//!   direction, as the processor route of an entity reads a date-time or a
//!   unit code. That holds for every core term expanding to value objects, not
//!   for date-times alone: such a core member holds an NGSI-LD String, number
//!   or boolean, which carries no language, direction or datatype of its own,
//!   so the scalar is all of the value the core member can hold.
//! - A core term whose definition shapes its values (a list, a language map,
//!   an index map, one JSON literal) holds no other term's values.
//!
//! The NGSI-LD Null, in either expanded spelling, is read as the Null wherever
//! the core term expands values to node references or value objects. What is
//! read takes the shape the member was written in: an array where the client
//! wrote one (an array of one under a `@set` term counted as its element, as a
//! reader takes it for a term defining the core term faithfully) or where the
//! expansion holds several values, one value otherwise.

use crate::{
    assembly::{member_value::reference_id, null_sentinel::is_null},
    expanded_tree::{ExpandedItem, Scalar},
    held_member_refusal::HeldMemberRefusal,
    processor_decoding::decode_member_values,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_jsonld::{core_term_values::CoreTermValues, redefined_member_expansion::RedefinedMemberExpansion};
use andromeda_ngsi_ld_lexicon::time::instant_serde::required;
use andromeda_ngsi_ld_number::spelled_number::SpelledNumber;
use andromeda_ngsi_ld_representation::{
    container_terms::{MapValues, TermContainer, map_values},
    held_member::{HeldMember, HeldReading},
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use chrono::{DateTime, Utc};
use iri_rs::Iri;
use serde::Serialize;

/// One value a held member is read as, in the core member's place.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum HeldValue<'i> {
    /// A string: an IRI, the text of a value object, or the NGSI-LD Null.
    Text(&'i str),
    /// A number, as the exact text the processor kept.
    Number(SpelledNumber<'i>),
    /// A boolean.
    Boolean(bool),
    /// An instant, as the string the broker spells it with.
    Instant(#[serde(serialize_with = "required::serialize")] DateTime<Utc>),
}

/// Read `member` as the JSON-LD processor expands it under the request's
/// context, through `expansion`.
///
/// # Errors
///
/// Returns [`HeldMemberRefusal`] naming the core member when the processor
/// refuses the member, or expands it to no value the core member holds.
pub async fn read_held_member(expansion: &RedefinedMemberExpansion, member: &HeldMember) -> Result<HeldReading, HeldMemberRefusal> {
    let term = member.term();
    let written = expansion
        .expand_member(term.term().as_str(), member.value())
        .await
        .map_err(|source| HeldMemberRefusal::Unexpandable {
            member: term.clone(), // clone: the refusal outlives the borrowed member
            source: Box::new(source),
        })?;
    let written = decode_member_values(written).map_err(|source| HeldMemberRefusal::Unshaped {
        member: term.clone(), // clone: the refusal outlives the borrowed member
        source: Box::new(source),
    })?;
    let faithful = faithful_value(member).map_err(|source| HeldMemberRefusal::Unwritable {
        member: term.clone(), // clone: the refusal outlives the borrowed member
        source,
    })?;
    let core_reading = read_under_core_term(expansion, term.core(), faithful.as_ref().unwrap_or(member.value())).await;
    if core_reading.as_ref() == Some(&written) {
        return Ok(HeldReading::AsWritten);
    }
    let expected = expansion.core_term_values(term.core());
    let values = written
        .iter()
        .flatten()
        .map(|item| held_value(expected, item))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| HeldMemberRefusal::Unheld {
            member: term.clone(), // clone: the refusal outlives the borrowed member
            expected,
        })?;
    let read = match values.as_slice() {
        [one] if !written_as_array(member) => JsonLiteral::admit_value(one),
        all => JsonLiteral::admit_value(all),
    };
    read.map(HeldReading::Read).map_err(|source| HeldMemberRefusal::Unwritable {
        member: term.clone(), // clone: the refusal outlives the borrowed member
        source,
    })
}

/// The value a reader takes from `member` for a term defining its core term
/// faithfully, where that is not the value as written: the value a map
/// container holds. `None` takes the value as written. Either is undone the
/// same way where the member is delivered.
fn faithful_value(member: &HeldMember) -> Result<Option<JsonLiteral>, JsonLiteralError> {
    match member.term().container() {
        Some(TermContainer::Map) => match map_values(member.value().piece()) {
            MapValues::AsWritten(_) => Ok(None),
            MapValues::One(value) => value.to_literal().map(Some),
            MapValues::Several(values) => JsonLiteral::admit_value(&values).map(Some),
        },
        Some(TermContainer::Set | TermContainer::Nest) | None => Ok(None),
    }
}

/// The values `value` expands to when written under the core term `core`
/// itself, or `None` where the processor refuses that.
async fn read_under_core_term(expansion: &RedefinedMemberExpansion, core: &str, value: &JsonLiteral) -> Option<Option<Vec<ExpandedItem>>> {
    let document = expansion.expand_member(core, value).await.ok()?;
    decode_member_values(document).ok()
}

/// The value `item` is read as where the core term expands a value to
/// `expected`, or `None` where the core member holds no such value.
fn held_value(expected: CoreTermValues, item: &ExpandedItem) -> Option<HeldValue<'_>> {
    match (expected, item) {
        (CoreTermValues::References | CoreTermValues::Literals, item) if is_null(item) => Some(HeldValue::Text(NULL_URI.as_str())),
        (CoreTermValues::References, ExpandedItem::Node(node)) => reference_id(node).filter(|id| Iri::parse(*id).is_ok()).map(HeldValue::Text),
        (CoreTermValues::Literals, ExpandedItem::Value(value)) => match &value.scalar {
            Scalar::String(text) => Some(HeldValue::Text(text.as_str())),
            Scalar::Number(text) => Some(HeldValue::Number(SpelledNumber(text.as_str()))),
            Scalar::Boolean(flag) => Some(HeldValue::Boolean(*flag)),
            Scalar::Instant(instant) => Some(HeldValue::Instant(*instant)),
        },
        (
            CoreTermValues::Shaped,
            ExpandedItem::Value(_) | ExpandedItem::Node(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_),
        )
        | (CoreTermValues::References, ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_))
        | (CoreTermValues::Literals, ExpandedItem::Node(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_)) => None,
    }
}

/// Whether the member was written as an array, an array of one under a `@set`
/// term being its one element.
fn written_as_array(member: &HeldMember) -> bool {
    match (member.value().piece().elements(), member.term().container()) {
        (Some(elements), Some(TermContainer::Set)) => elements.len() != 1,
        (Some(_), Some(TermContainer::Map | TermContainer::Nest) | None) => true,
        (None, Some(_) | None) => false,
    }
}
