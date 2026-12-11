//! Reading the `unitCode` of a compact attribute instance or merge fragment.
//!
//! Table 5.2.5-1 types `unitCode` as a String holding a UN/CEFACT common code.
//! The core term has no type mapping, so a context with a default `@language`
//! or `@direction` has JSON-LD compaction write the code as a value object
//! (JSON-LD 1.1 API section 6.3.2), and a client may write it so: either form
//! names the same code, and the member keeps the form it is written in.
//!
//! Absent is no unit, and a JSON `null` is no value of any member (clause
//! 5.2.1). In a merge fragment the NGSI-LD Null removes the unit held (clause
//! 5.5.12).

use crate::{
    attribute::{
        instance_node::required,
        member_value_reading::{attribute_name, refused_member},
        patched::Patched,
    },
    formed_string::FormedString,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
};
use andromeda_ngsi_ld_lexicon::unit_code_resolution::{UnitCodeRefusal, resolve_unit_code};
use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    string_literal::{ValueObjectFault, is_null_string, string_literal},
};
use cefact_units::UnitCode;
use thiserror::Error;

/// Why a `unitCode` member names no unit.
#[derive(Debug, Error)]
pub enum UnitCodeFault {
    /// The member is neither a string nor a value object holding one.
    #[error("'unitCode' is neither a string nor a value object holding one")]
    NotAString,
    /// The member is a value object holding no string.
    #[error(transparent)]
    ValueObject(#[from] ValueObjectFault),
    /// The string names no UN/CEFACT common code.
    #[error(transparent)]
    Code(#[from] UnitCodeRefusal),
}

/// The `unitCode` of an instance of the attribute named `attribute`.
///
/// # Errors
///
/// Returns [`NodeRefusal::Null`] for a JSON `null` member and
/// [`NodeRefusal::UnitCodeUnusable`] for a member naming no common code.
pub(crate) fn unit_code_member<'n, N: CompactNode<'n>>(attribute: &str, member: Option<N>) -> Result<Option<FormedString<UnitCode>>, NodeReadError> {
    member.map(|member| unit_code(attribute, member)).transpose()
}

/// The `unitCode` of a merge fragment of the attribute named `attribute`: a
/// code to set, or the NGSI-LD Null, bare or as a value object, removing the
/// one held.
///
/// # Errors
///
/// As [`unit_code_member`].
pub(crate) fn patched_unit_code_member<'n, N: CompactNode<'n>>(
    attribute: &str,
    member: Option<N>,
) -> Result<Option<Patched<FormedString<UnitCode>>>, NodeReadError> {
    match member {
        None => Ok(None),
        Some(member) if is_null_string(member) => Ok(Some(Patched::Null)),
        Some(member) => unit_code(attribute, member).map(|code| Some(Patched::Set(code))),
    }
}

/// The code a present `unitCode` member names, located at the member.
fn unit_code<'n, N: CompactNode<'n>>(attribute: &str, member: N) -> Result<FormedString<UnitCode>, NodeReadError> {
    let member = required(member, RefusedMember::UnitCode)?;
    match formed_unit_code(member) {
        Ok(code) => Ok(code),
        Err(source) => Err(refused_member(
            RefusedMember::UnitCode,
            NodeRefusal::UnitCodeUnusable {
                attribute: attribute_name(attribute)?,
                source,
            },
        )),
    }
}

/// The code `node` names, bare or as a value object.
fn formed_unit_code<'n, N: CompactNode<'n>>(node: N) -> Result<FormedString<UnitCode>, UnitCodeFault> {
    let literal = string_literal(node)?.ok_or(UnitCodeFault::NotAString)?;
    Ok(FormedString::new(resolve_unit_code(&literal.text)?, literal.form))
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::{instance::Attribute, member_reading::MemberReading, merge_member::MergeMember, patched::Patched, unit_code_member::UnitCodeFault},
        formed_string::FormedString,
        node_refusal::{NodeReadError, NodeRefusal},
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_representation::string_literal::{StringForm, ValueObjectFault};
    use cefact_units::UnitCode;
    use sonic_rs::{Value, json};

    /// The instance `value` reads as.
    fn instance(value: &Value) -> Result<Attribute, NodeReadError> {
        let text = RawJson::validated(value.to_string()).expect("the fixture is JSON");
        Attribute::from_node("temperature", text.piece())
    }

    /// The `unitCode` of the instance `value` reads as.
    fn unit_code(value: &Value) -> Option<FormedString<UnitCode>> {
        match instance(value).expect("the instance reads") {
            Attribute::Property(property) => property.unit_code,
            Attribute::GeoProperty(geo_property) => geo_property.unit_code,
            Attribute::ListProperty(list_property) => list_property.unit_code,
            other @ (Attribute::Relationship(_)
            | Attribute::VocabProperty(_)
            | Attribute::LanguageProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListRelationship(_)) => panic!("no family with a unitCode: {other:?}"),
        }
    }

    /// The refusal of the `unitCode` of the instance `value`.
    fn unusable(value: &Value) -> UnitCodeFault {
        let Err(NodeReadError::Refused(refused)) = instance(value) else {
            panic!("{value} is refused");
        };
        let NodeRefusal::UnitCodeUnusable { source, .. } = refused.refusal else {
            panic!("{value} is refused for its unit code: {refused:?}");
        };
        source
    }

    /// Table 5.2.5-1 and JSON-LD 1.1 API section 6.3.2: the code compaction
    /// writes as a value object under a default language is the same code.
    #[test]
    fn a_unit_code_reads_alike_from_both_forms_on_every_family_with_one() {
        for (family, value) in [
            ("Property", json!({"value": 21})),
            ("GeoProperty", json!({"value": {"type": "Point", "coordinates": [1, 2]}})),
            ("ListProperty", json!({"valueList": [1, 2]})),
        ] {
            for (written, form) in [(json!("CEL"), StringForm::Bare), (json!({"@value": "CEL"}), StringForm::ValueObject)] {
                let mut instance = value.clone();
                instance["type"] = json!(family);
                instance["unitCode"] = written;
                pretty_assertions::assert_eq!(unit_code(&instance), Some(FormedString::new(UnitCode::Cel, form)), "{instance}");
            }
        }
    }

    /// The member keeps its form, so it is written back as it was read.
    #[test]
    fn a_unit_code_is_written_back_in_the_form_it_was_read_in() {
        for written in [json!("CEL"), json!({"@value": "CEL"})] {
            let property = json!({"type": "Property", "value": 21, "unitCode": written});
            let read = sonic_rs::to_string(&instance(&property).expect("the instance reads"))
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serialises");
            pretty_assertions::assert_eq!(read, property);
        }
    }

    #[test]
    fn a_unit_code_naming_no_common_code_is_refused_in_either_form() {
        for written in [json!("Celsius"), json!({"@value": "Celsius"})] {
            let refused = unusable(&json!({"type": "Property", "value": 21, "unitCode": written}));
            assert!(matches!(refused, UnitCodeFault::Code(_)), "{refused:?}");
        }
    }

    #[test]
    fn a_unit_code_that_is_no_string_is_refused() {
        let refused = unusable(&json!({"type": "Property", "value": 21, "unitCode": 5}));
        assert!(matches!(refused, UnitCodeFault::NotAString), "{refused:?}");
        let refused = unusable(&json!({"type": "Property", "value": 21, "unitCode": {"@value": "CEL", "@type": "https://example.org/Unit"}}));
        assert!(
            matches!(&refused, UnitCodeFault::ValueObject(ValueObjectFault::ForeignMember { member }) if member.as_ref() == "@type"),
            "{refused:?}"
        );
    }

    /// Clause 5.5.12: a merge fragment sets a code in either form, or
    /// removes the one held by the NGSI-LD Null.
    #[test]
    fn a_merge_fragment_reads_a_unit_code_in_either_form() {
        for (written, expected) in [
            (json!("CEL"), Patched::Set(FormedString::new(UnitCode::Cel, StringForm::Bare))),
            (
                json!({"@value": "CEL"}),
                Patched::Set(FormedString::new(UnitCode::Cel, StringForm::ValueObject)),
            ),
            (json!("urn:ngsi-ld:null"), Patched::Null),
            (json!({"@value": "urn:ngsi-ld:null"}), Patched::Null),
        ] {
            let fragment = json!({"type": "Property", "value": 21, "unitCode": written});
            let text = RawJson::validated(fragment.to_string()).expect("the fixture is JSON");
            let MergeMember::Single(instance) = MergeMember::from_node("temperature", text.piece()).expect("the fragment reads") else {
                panic!("{fragment} is one instance");
            };
            pretty_assertions::assert_eq!(instance.unit_code, Some(expected), "{fragment}");
        }
    }
}
