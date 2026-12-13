//! A `GeoProperty` `value` held for the JSON-LD processor, made ready for it.
//!
//! A value written under a term that redefines `value`, and every value inside
//! an attribute written under a term that redefines the core attribute it
//! stands for, is held as written and expanded by the processor under the term
//! it was written with (clause 5.5.7). A geometry written as a JSON string
//! (clause 4.7.2) is one spelling of the geometry, which the processor would
//! expand as a plain string literal, so the string is read first, by the
//! reader the compact model reads every `GeoProperty` value with, and held
//! again as the geometry object it encodes. The processor then expands that
//! object under the term, its foreign members and `id` named by the term's
//! context as an object's are, and a term typing the value `@json` keeps it a
//! JSON literal, which is no geometry. Any other value, the NGSI-LD Null
//! included, is held as written.

use crate::{
    attribute::{geo_property_value::GeoPropertyValue, instance_node::geo_value},
    node_refusal::{NodeReadError, RefusedMember},
    redefined_reading::{hold_under, refused},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    redefined_members::RedefinedMembers,
    redefining_term::RedefiningTerm,
    string_literal::string_literal,
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::is_ngsi_ld_null;

/// What a `GeoProperty` value held for the JSON-LD processor is held as.
#[derive(Debug)]
pub(crate) enum HeldGeoValue {
    /// As written: no clause 4.7.2 string, or the NGSI-LD Null.
    AsWritten,
    /// As the geometry object the string it is written as encodes.
    Geometry(JsonLiteral),
    /// Not at all: a string past the position limit, which records it no
    /// further than the limit (clause 6.3.2).
    Oversized,
}

/// How a `GeoProperty` `value` written under a redefining term is taken.
#[derive(Debug)]
pub(crate) enum HeldGeometry<N> {
    /// Held for the JSON-LD processor: as the geometry object a string
    /// encodes, or as written.
    Held,
    /// A string past the position limit, not held: the node is read as the
    /// instance's value, which records it no further than the limit, and the
    /// write holding it is refused for its size (clause 6.3.2).
    Oversized(N),
}

/// The member of a `GeoProperty` instance a held geometry stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeoMember {
    /// `value`.
    Value,
    /// `previousValue`, which a notification carries under `showChanges`.
    Previous,
}

impl GeoMember {
    /// The member a refusal names.
    const fn refused_as(self) -> RefusedMember {
        match self {
            GeoMember::Value => RefusedMember::Value(AttributeType::GeoProperty),
            GeoMember::Previous => RefusedMember::Previous(AttributeType::GeoProperty),
        }
    }

    /// The member's core compact name.
    const fn core_name(self) -> &'static str {
        match self {
            GeoMember::Value => AttributeType::GeoProperty.compact_value_key(),
            GeoMember::Previous => AttributeType::GeoProperty.previous_key(),
        }
    }
}

/// What `member`, the `GeoProperty` geometry standing in `slot` held for the
/// JSON-LD processor, is held as: a clause 4.7.2 string, bare or as a value
/// object, as the geometry object it encodes, any other value as written.
///
/// # Errors
///
/// Returns the refusal of a string that encodes no geometry clause 4.7.1
/// admits, located at the core member `slot` names as the refusal of a member
/// written under the core term is, and `NodeRefusal::Redefined` for a
/// geometry no JSON literal admits.
pub(crate) fn held_geo_value<'n, N: CompactNode<'n>>(member: N, slot: GeoMember) -> Result<HeldGeoValue, NodeReadError> {
    let encodes_a_geometry = matches!(string_literal(member), Ok(Some(literal)) if !is_ngsi_ld_null(&literal.text));
    if !encodes_a_geometry {
        return Ok(HeldGeoValue::AsWritten);
    }
    match geo_value(member, slot.refused_as())? {
        GeoPropertyValue::Geometry(geometry) => JsonLiteral::admit_value(&geometry)
            .map(HeldGeoValue::Geometry)
            .map_err(|source| refused(source, slot.core_name())),
        GeoPropertyValue::Oversized(_) => Ok(HeldGeoValue::Oversized),
        GeoPropertyValue::Null(_) => Ok(HeldGeoValue::AsWritten),
    }
}

/// Hold `member`, the `GeoProperty` geometry standing in `slot` written under
/// `term`, in `held` as [`held_geo_value`] takes it.
///
/// # Errors
///
/// As [`held_geo_value`], and [`NodeRefusal::Redefined`] for a value no JSON
/// literal admits.
#[cold]
pub(crate) fn hold_geometry_under<'n, N: CompactNode<'n>>(
    held: &mut RedefinedMembers,
    term: &RedefiningTerm,
    member: N,
    slot: GeoMember,
) -> Result<HeldGeometry<N>, NodeReadError> {
    match held_geo_value(member, slot)? {
        HeldGeoValue::AsWritten => hold_under(held, term, member)?,
        HeldGeoValue::Geometry(object) => held.hold_under(term, object),
        HeldGeoValue::Oversized => return Ok(HeldGeometry::Oversized(member)),
    }
    Ok(HeldGeometry::Held)
}

#[cfg(test)]
mod tests {
    use crate::attribute::{
        geo_property_value::GeoPropertyValue,
        instance::{Attribute, AttributeValue},
        member_reading::MemberReading,
        value_member::ValueMember,
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_representation::{
        compact_node::{bounded_piece::BoundedPiece, context_reading::ContextReading},
        container_terms::ContainerTerms,
        context_terms::ContextTerms,
        core_term_aliases::CoreTermAliases,
        expansion_key_terms::ExpansionKeyTerms,
        value_budget::ValueBudget,
    };
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    /// The terms of a context redefining `value` under `v`.
    fn redefining() -> ContextTerms {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.redefine("v", "value");
        ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
    }

    /// The one `GeoProperty` instance `written` is, read under `terms`.
    fn geo_property(written: &Value, terms: &ContextTerms) -> Attribute {
        let text = RawJson::validated(written.to_string()).expect("the member is JSON");
        match AttributeValue::from_node("footprint", terms.reading().read(text.piece())).expect("the member reads") {
            AttributeValue::Single(instance) => *instance,
            other @ (AttributeValue::Multiple(_) | AttributeValue::NgsiLdNull) => panic!("one instance: {other:?}"),
        }
    }

    /// The values the instance `attribute` holds as written, by key.
    fn held(attribute: &Attribute) -> Vec<(String, Value)> {
        attribute
            .common()
            .redefined
            .iter()
            .map(|member| {
                (
                    member.key().as_str().to_owned(),
                    sonic_rs::from_str(member.value().piece().text()).expect("JSON"),
                )
            })
            .collect()
    }

    /// A Polygon with a `bbox`, a foreign member and an `id`, its members in
    /// the order the geometry writes them.
    fn plot() -> Value {
        json!({
            "type": "Polygon",
            "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]],
            "bbox": [0, 0, 1, 1],
            "id": "urn:ngsi-ld:Geometry:plot",
            "title": "plot"
        })
    }

    /// Clause 4.7.2 with clause 5.5.7: a string under a term redefining
    /// `value`, bare or as a value object, is held as the geometry object it
    /// encodes, for the processor to expand under the term as it expands the
    /// object.
    #[test]
    fn a_held_string_geometry_is_held_as_the_geometry_object_it_encodes() {
        let terms = redefining();
        let object = plot();
        for value in [json!(object.to_string()), json!({"@value": object.to_string()}), object.clone()] {
            let attribute = geo_property(&json!({"type": "GeoProperty", "v": value}), &terms);
            let Attribute::GeoProperty(geo) = &attribute else {
                panic!("a GeoProperty: {attribute:?}");
            };
            assert!(matches!(geo.value, ValueMember::Redefined), "{value}: {:?}", geo.value);
            pretty_assertions::assert_eq!(held(&attribute), vec![("v".to_owned(), object.clone())], "{value}");
        }
    }

    /// Clause 4.5.0: the NGSI-LD Null is no geometry, and is held as written.
    #[test]
    fn a_held_null_and_a_held_number_are_held_as_written() {
        let terms = redefining();
        for value in [json!("urn:ngsi-ld:null"), json!(7)] {
            let attribute = geo_property(&json!({"type": "GeoProperty", "v": value}), &terms);
            pretty_assertions::assert_eq!(held(&attribute), vec![("v".to_owned(), value)]);
        }
    }

    /// A held string that encodes no geometry is refused at the core member
    /// `value`, as one written under the core term is.
    #[test]
    fn a_held_string_that_encodes_no_geometry_is_refused_at_the_value() {
        let terms = redefining();
        let text = RawJson::validated(json!({"type": "GeoProperty", "v": "POINT(1 2)"}).to_string()).expect("JSON");
        let refused = AttributeValue::from_node("footprint", terms.reading().read(text.piece())).expect_err("no JSON text");
        assert!(refused.to_string().contains("/value"), "{refused}");
        let text =
            RawJson::validated(json!({"type": "GeoProperty", "v": json!({"type": "Point", "coordinates": [1, 2], "@id": "urn:x"}).to_string()}).to_string())
                .expect("JSON");
        AttributeValue::from_node("footprint", terms.reading().read(text.piece())).expect_err("a keyword member");
    }

    /// Clause 6.3.2: a held string past the position limit is read as the
    /// instance's value, past the limit, so the write is refused for its size.
    #[test]
    fn a_held_string_past_the_position_limit_reads_as_an_oversized_value() {
        let terms = redefining();
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]}).to_string();
        let text = RawJson::validated(json!({"type": "GeoProperty", "v": line}).to_string()).expect("JSON");
        let budget = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")));
        let limit = GeometryPositionLimit::new(NonZeroUsize::new(3).expect("a positive limit"));
        let node = terms.reading().read(BoundedPiece::new(text.piece(), limit, &budget));
        let AttributeValue::Single(instance) = AttributeValue::from_node("footprint", node).expect("the member reads") else {
            panic!("one instance");
        };
        let Attribute::GeoProperty(geo) = *instance else {
            panic!("a GeoProperty");
        };
        assert!(matches!(geo.value, ValueMember::Read(GeoPropertyValue::Oversized(_))), "{:?}", geo.value);
        assert!(geo.common.redefined.is_empty(), "{:?}", geo.common.redefined);
    }

    /// Clause 6.3.2: a held string past the position limit keeps the write
    /// refused for its size, whatever `value` written under the core term
    /// follows it.
    #[test]
    fn a_held_string_past_the_position_limit_stays_oversized_beside_a_core_value() {
        let terms = redefining();
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]}).to_string();
        let written = json!({"type": "GeoProperty", "v": line, "value": {"type": "Point", "coordinates": [0, 0]}}).to_string();
        let text = RawJson::validated(written).expect("JSON");
        let budget = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")));
        let limit = GeometryPositionLimit::new(NonZeroUsize::new(3).expect("a positive limit"));
        let node = terms.reading().read(BoundedPiece::new(text.piece(), limit, &budget));
        let AttributeValue::Single(instance) = AttributeValue::from_node("footprint", node).expect("the member reads") else {
            panic!("one instance");
        };
        let Attribute::GeoProperty(geo) = *instance else {
            panic!("a GeoProperty");
        };
        assert!(matches!(geo.value, ValueMember::Read(GeoPropertyValue::Oversized(_))), "{:?}", geo.value);
    }

    /// Clause 4.7.2 with clause 5.5.7: a string a notification carries as the
    /// `previousValue` of a `GeoProperty`, under a term redefining it, is held
    /// as the geometry object it encodes, as a held `value` is.
    #[test]
    fn a_held_previous_value_string_is_held_as_the_geometry_object_it_encodes() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.redefine("pv", "previousValue");
        let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
        let object = plot();
        let written = json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [0, 0]}, "pv": object.to_string()});
        let attribute = geo_property(&written, &terms);
        pretty_assertions::assert_eq!(held(&attribute), vec![("pv".to_owned(), object)]);
    }

    /// A string written under the core term `value` is read as the value and
    /// never held.
    #[test]
    fn a_string_under_the_core_term_is_read_as_the_value_not_held() {
        let text = RawJson::validated(json!({"type": "GeoProperty", "value": plot().to_string()}).to_string()).expect("JSON");
        let AttributeValue::Single(instance) =
            AttributeValue::from_node("footprint", ContextReading::keyword_spellings().read(text.piece())).expect("the member reads")
        else {
            panic!("one instance");
        };
        assert!(matches!(instance.as_ref(), Attribute::GeoProperty(geo) if geo.common.redefined.is_empty()));
    }
}
