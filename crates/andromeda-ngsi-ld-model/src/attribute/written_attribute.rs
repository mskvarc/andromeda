//! The bare Attribute Fragment of a Partial Attribute Update or a Replace
//! Attribute (ETSI GS CIM 009 clauses 5.6.4 and 5.6.19) as a request wrote it.
//!
//! The fragment is the attribute itself, written without the name it stands
//! under: the request path carries that name, and the name decides part of
//! what the fragment is (clause 4.5.2.2 admits the seals only on the
//! `ngsildproof` Property). The body is therefore held as the JSON it was
//! written as, its top-level `@context` left out, until it is read under the
//! name.

use crate::{
    attribute::member_reading::MemberReading,
    bounded_read_failure::BoundedReadFailure,
    node_refusal::{NodeReadError, RefusedNode},
    request_body::{Bounding, DecodeBounds, HeldMembers, RequestBody},
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, bounded_piece::BoundedPiece, context_reading::ContextReading, produced_node::ProducedNode},
    value_budget::ValueBudget,
};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::{Deserialize, Serialize, Serializer, de::Error as DeserializeError};
use std::borrow::Cow;
use thiserror::Error;

/// A request body that is no JSON object, which no attribute fragment is.
#[derive(Debug, Error)]
#[error("an attribute fragment is a JSON object")]
struct FragmentNotAnObject;

/// The members of a written object other than its `@context`, in the order
/// they were written.
struct WithoutContext<'m, 'a>(&'m [(Cow<'a, str>, JsonPiece<'a>)]);

// Hand-written: the object is written from pieces of the request text, each
// member's value as written, which no derive over a slice of pairs spells.
impl Serialize for WithoutContext<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.0
                .iter()
                .filter(|(name, _)| name != keyword::CONTEXT)
                .map(|(name, value)| (name.as_ref(), value)),
        )
    }
}

/// A bare Attribute Fragment as a request wrote it, its `@context` left out.
#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct WrittenAttribute {
    /// The fragment as the JSON text it was written as.
    literal: JsonLiteral,
    /// The bounds the fragment is read within, when the stack published them.
    #[serde(skip)]
    bounds: Option<DecodeBounds>,
}

impl RequestBody for WrittenAttribute {
    /// The fragment keeps the bounds, and [`WrittenAttribute::read`] records
    /// each geometry and each growing member within them.
    const BOUNDING: Bounding<WrittenAttribute> = Bounding::Within(WrittenAttribute::held_within);
    /// The fragment is held as written, and a member of it under a term
    /// redefining a core term stays so once it is read for its attribute.
    const HELD_MEMBERS: HeldMembers = HeldMembers::AsWritten;

    /// Hold the fragment as written, its top-level `@context` left out: which
    /// members it has depends on the attribute it is read for, so the reading
    /// of its context is applied once, by [`WrittenAttribute::read`].
    fn from_request_piece(piece: JsonPiece<'_>, _reading: ContextReading<'_>) -> Result<WrittenAttribute, sonic_rs::Error> {
        let members = piece.members().ok_or_else(|| sonic_rs::Error::custom(FragmentNotAnObject))?;
        let literal = JsonLiteral::admit_value(&WithoutContext(&members)).map_err(sonic_rs::Error::custom)?;
        Ok(WrittenAttribute { literal, bounds: None })
    }
}

impl WrittenAttribute {
    /// The fragment held as written, as [`RequestBody::from_request_piece`]
    /// holds it, together with `bounds`: the fragment is read within them once
    /// the attribute it stands for is named.
    ///
    /// # Errors
    ///
    /// Returns [`BoundedReadFailure::Unreadable`] with the reader's failure,
    /// positioned in the text.
    fn held_within(piece: JsonPiece<'_>, reading: ContextReading<'_>, bounds: DecodeBounds) -> Result<WrittenAttribute, BoundedReadFailure> {
        let mut written = WrittenAttribute::from_request_piece(piece, reading)?;
        written.bounds = Some(bounds);
        Ok(written)
    }

    /// The member the fragment is, written for the attribute `attribute`, as a
    /// Context Producer wrote it under a context read as `reading` reads it:
    /// each member is read as the core term it stands for and without the
    /// container of its term, and the system members of clause 5.2.2 it carries
    /// are not read. A fragment decoded within bounds is read within them: a
    /// geometry and a growing member are recorded no further than the bounds
    /// let an entity hold (clause 6.3.2).
    ///
    /// # Errors
    ///
    /// Returns the [`RefusedNode`] of a fragment no clause admits where an
    /// attribute stands, located from the fragment.
    pub fn read<M: MemberReading>(&self, attribute: &AttributeName, reading: ContextReading<'_>) -> Result<M, RefusedNode> {
        match self.bounds {
            Some(bounds) => {
                let values = ValueBudget::new(bounds.entity_values());
                read_node(
                    attribute,
                    BoundedPiece::new(self.literal.piece(), bounds.geometry_positions(), &values),
                    reading,
                )
            }
            None => read_node(attribute, self.literal.piece(), reading),
        }
    }
}

/// The member `node` is for the attribute `attribute`, read through `reading`.
fn read_node<'n, M: MemberReading, N: CompactNode<'n>>(attribute: &AttributeName, node: N, reading: ContextReading<'n>) -> Result<M, RefusedNode> {
    match M::from_fragment_node(attribute.as_str(), ProducedNode::fragment(reading.read(node))) {
        Ok(member) => Ok(member),
        Err(NodeReadError::Refused(refused)) => Err(refused),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::{
            instance::{Attribute, AttributeValue},
            merge_member::MergeMember,
            written_attribute::WrittenAttribute,
        },
        node_refusal::NodeRefusal,
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
    };
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_number::json_value::{
        json_pointer::{JsonPointer, PathSegment},
        value_census::JsonValueLimit,
    };
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use std::num::NonZeroUsize;

    fn name(raw: &str) -> AttributeName {
        raw.parse().expect("a valid attribute name")
    }

    /// The fragment's `@context` is the request's, not a member of the
    /// attribute, and a Context Producer's system members are not read.
    #[test]
    fn a_fragment_is_read_without_its_context_and_system_members() {
        let written = WrittenAttribute::from_request_text(
            br#"{"@context": "https://example.org/context.jsonld", "type": "Property", "value": 7, "createdAt": "nonsense"}"#,
            ContextReading::keyword_spellings(),
        )
        .expect("the fragment decodes");
        let member: AttributeValue = written.read(&name("speed"), ContextReading::keyword_spellings()).expect("a Property");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&member).expect("written"), r#"{"type":"Property","value":7}"#);
    }

    /// The name decides the seals: under `ngsildproof` they are the Property's
    /// own, under any other name they are refused (clause 4.5.2.2).
    #[test]
    fn the_attribute_name_decides_what_a_seal_is() {
        let written = WrittenAttribute::from_request_text(
            br#"{"type": "Property", "value": {"proofValue": "z"}, "entityIdSealed": "urn:ngsi-ld:T:1"}"#,
            ContextReading::keyword_spellings(),
        )
        .expect("the fragment decodes");
        written
            .read::<AttributeValue>(&name("ngsildproof"), ContextReading::keyword_spellings())
            .expect("a proof's seal");
        written
            .read::<AttributeValue>(&name("speed"), ContextReading::keyword_spellings())
            .expect_err("a seal elsewhere is refused");
    }

    /// A partial update reads the fragment as the merge member it is
    /// (clause 5.6.4): an instance may leave its value out.
    #[test]
    fn a_partial_update_reads_an_instance_without_its_value() {
        let written = WrittenAttribute::from_request_text(br#"{"type": "Property", "unitCode": "CEL"}"#, ContextReading::keyword_spellings())
            .expect("the fragment decodes");
        written
            .read::<MergeMember>(&name("temperature"), ContextReading::keyword_spellings())
            .expect("a merge member");
        written
            .read::<AttributeValue>(&name("temperature"), ContextReading::keyword_spellings())
            .expect_err("a whole attribute requires its value");
    }

    /// An empty Attribute Fragment is an RFC 7396 patch naming nothing
    /// (clause 5.4): a partial update reads it as an instance that writes no
    /// member, while a replacement, which writes a whole attribute, refuses it
    /// for the value it lacks (clause 5.2.5).
    #[test]
    fn an_empty_fragment_is_an_instance_writing_nothing() {
        let written = WrittenAttribute::from_request_text(b"{}", ContextReading::keyword_spellings()).expect("the fragment decodes");
        let MergeMember::Single(instance) = written
            .read::<MergeMember>(&name("speed"), ContextReading::keyword_spellings())
            .expect("a merge member")
        else {
            panic!("one instance");
        };
        assert!(
            instance.family.is_none() && instance.value.is_none() && instance.sub_attributes.is_empty(),
            "{instance:?}"
        );
        pretty_assertions::assert_eq!(sonic_rs::to_string(&instance).expect("written"), "{}");
        written
            .read::<AttributeValue>(&name("speed"), ContextReading::keyword_spellings())
            .expect_err("a whole attribute requires its value");
    }

    /// A fragment that names neither a family nor a value member is the
    /// instance it updates, not the value of a concise Property: its members
    /// are the instance's own.
    #[test]
    fn a_fragment_without_type_or_value_writes_the_members_it_names() {
        let written =
            WrittenAttribute::from_request_text(br#"{"unitCode": "CEL", "accuracy": 0.5}"#, ContextReading::keyword_spellings()).expect("the fragment decodes");
        let MergeMember::Single(instance) = written
            .read::<MergeMember>(&name("temperature"), ContextReading::keyword_spellings())
            .expect("a merge member")
        else {
            panic!("one instance");
        };
        assert!(instance.family.is_none() && instance.value.is_none(), "{instance:?}");
        assert!(instance.unit_code.is_some(), "{instance:?}");
        assert!(instance.sub_attributes.contains_key("accuracy"), "{instance:?}");
    }

    /// A JSON `null` is held as written wherever the fragment holds it, so its
    /// refusal names the member it stands at: a member's own `null` is refused
    /// by the reading, and one inside a value, which JSON-LD 1.1 API Expansion
    /// step 13.10 drops, is left to the clause 4.6.4 key rule.
    #[test]
    fn a_null_in_a_fragment_is_held_as_written_and_refused_where_it_stands() {
        let inside = WrittenAttribute::from_request_text(
            br#"{"type": "Property", "value": {"street": null, "city": "y"}}"#,
            ContextReading::keyword_spellings(),
        )
        .expect("the fragment decodes");
        inside
            .read::<MergeMember>(&name("address"), ContextReading::keyword_spellings())
            .expect("a merge member");
        let member =
            WrittenAttribute::from_request_text(br#"{"type": "Property", "value": null}"#, ContextReading::keyword_spellings()).expect("the fragment decodes");
        let refused = member
            .read::<MergeMember>(&name("address"), ContextReading::keyword_spellings())
            .expect_err("a null value is refused");
        assert!(matches!(refused.refusal, NodeRefusal::Null), "{refused}");
        pretty_assertions::assert_eq!(refused.path, JsonPointer::from_walk(&[PathSegment::Member("value")]));
    }

    fn bounded(text: &str, positions: usize, entity_values: usize) -> WrittenAttribute {
        let bounds = DecodeBounds::new(
            GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit")),
            JsonValueLimit::new(NonZeroUsize::new(entity_values).expect("a positive limit")),
        );
        read_within_bounds::<WrittenAttribute>(text.as_bytes(), ContextReading::keyword_spellings(), bounds).expect("the fragment decodes")
    }

    /// Clause 6.3.2: a geometry past the position limit is recorded no further
    /// than the limit, so writing it back is refused.
    #[test]
    fn a_fragment_geometry_past_the_position_limit_is_not_recorded_whole() {
        let text = r#"{"type": "GeoProperty", "value": {"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]}}"#;
        let within: AttributeValue = bounded(text, 4, 1_000)
            .read(&name("location"), ContextReading::keyword_spellings())
            .expect("a GeoProperty");
        sonic_rs::to_string(&within).expect("a geometry within the limit");
        let past: AttributeValue = bounded(text, 1, 1_000)
            .read(&name("location"), ContextReading::keyword_spellings())
            .expect("a GeoProperty");
        sonic_rs::to_string(&past).expect_err("a geometry past the limit is not recorded");
    }

    #[test]
    fn the_sub_attributes_of_a_fragment_past_the_value_limit_are_cut() {
        let sub_attributes = (0..80)
            .map(|index| format!(r#""s{index}": {{"type": "Property", "value": 1}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let text = format!(r#"{{"type": "Property", "value": 1, {sub_attributes}}}"#);
        let held = |entity_values: usize| match bounded(&text, 1_000, entity_values)
            .read::<AttributeValue>(&name("speed"), ContextReading::keyword_spellings())
            .expect("a Property")
        {
            AttributeValue::Single(attribute) => match *attribute {
                Attribute::Property(property) => property.common.sub_attributes.len(),
                other @ (Attribute::Relationship(_)
                | Attribute::VocabProperty(_)
                | Attribute::GeoProperty(_)
                | Attribute::LanguageProperty(_)
                | Attribute::JsonProperty(_)
                | Attribute::ListProperty(_)
                | Attribute::ListRelationship(_)) => panic!("not a Property: {other:?}"),
            },
            other @ (AttributeValue::NgsiLdNull | AttributeValue::Multiple(_)) => panic!("not one instance: {other:?}"),
        };
        assert!(held(10) < 80, "{}", held(10));
        pretty_assertions::assert_eq!(held(10_000), 80);
    }
}
