//! The Relationship attribute family (ETSI GS CIM 009 clause 5.2.6).

use crate::attribute::{common_fields::CommonAttributeFields, inline_entity::InlineEntity, one_or_many::OneOrMany, value_member::ValueMember};
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, uri::Uri};
use serde::Serialize;
use serde_with::skip_serializing_none;

/// NGSI-LD Relationship representation (ETSI GS CIM 009 clause 5.2.6).
#[skip_serializing_none]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relationship {
    /// One or more target object URIs.
    #[serde(skip_serializing_if = "ValueMember::is_redefined")]
    pub object: ValueMember<OneOrMany<Uri>>,
    /// Optional target node type(s), as written: type names or URIs (Table 5.2.6-1).
    pub object_type: Option<OneOrMany<CoercedTerm>>,
    /// Previous target object emitted in notifications when `showChanges` is active.
    pub previous_object: Option<OneOrMany<Uri>>,
    /// Inline linked entity or entities returned for `join=inline`.
    pub entity: Option<InlineEntity>,
    /// Members shared with every other attribute family.
    #[serde(flatten)]
    pub common: CommonAttributeFields,
}

#[cfg(test)]
mod tests {
    use crate::attribute::{instance::Attribute, one_or_many::OneOrMany, value_member::ValueMember};
    use andromeda_ngsi_ld_lexicon::coerced_term::CoercedTerm;

    /// Table 5.2.6-1 allows "short hand string(s) (type name) or URI(s)" as
    /// `objectType`, so a hyphenated type term the context defines is read in
    /// the single and the array form and serialised verbatim.
    #[test]
    fn a_hyphenated_object_type_term_is_read_in_both_forms_and_serialised_verbatim() {
        for (written, expected) in [
            (sonic_rs::json!("smart-building"), vec!["smart-building"]),
            (sonic_rs::json!(["smart-building", "schema:Place"]), vec!["smart-building", "schema:Place"]),
        ] {
            let attr: Attribute = sonic_rs::from_value(&sonic_rs::json!({"type": "Relationship", "object": "urn:ngsi-ld:Entity:1", "objectType": written}))
                .expect("relationship");
            let Attribute::Relationship(relationship) = attr else {
                panic!("expected Relationship");
            };
            let terms: Vec<&str> = relationship.object_type.iter().flat_map(OneOrMany::iter).map(CoercedTerm::as_str).collect();
            pretty_assertions::assert_eq!(terms, expected);
            pretty_assertions::assert_eq!(
                sonic_rs::to_string(&relationship)
                    .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                    .expect("serialises")["objectType"],
                written
            );
        }
    }

    #[test]
    fn an_object_type_holding_whitespace_is_refused() {
        assert!(
            sonic_rs::from_value::<Attribute>(&sonic_rs::json!({"type": "Relationship", "object": "urn:ngsi-ld:Entity:1", "objectType": "smart building"}))
                .is_err()
        );
    }

    #[test]
    fn relationship_round_trip_supports_object_arrays_and_object_type() {
        let json = sonic_rs::json!({
            "type": "Relationship",
            "object": ["urn:ngsi-ld:Entity:1", "urn:ngsi-ld:Entity:2"],
            "objectType": ["Building", "schema:Place"],
            "previousObject": "urn:ngsi-ld:Entity:0"
        });
        let attr: Attribute = sonic_rs::from_value(&json).expect("relationship");
        let Attribute::Relationship(relationship) = attr else {
            panic!("expected Relationship");
        };
        assert!(matches!(relationship.object, ValueMember::Read(OneOrMany::Many(_))));
        assert!(relationship.object_type.is_some());
        assert!(relationship.previous_object.is_some());
    }

    /// A Relationship target of `length` octets.
    fn long_target(length: usize) -> String {
        let prefix = "urn:ngsi-ld:Stop:";
        format!("{prefix}{}", "s".repeat(length - prefix.len()))
    }

    /// Clause 4.6.2 sets no length on a URI, and a Relationship's `object`
    /// (Table 5.2.6-1) is "Valid URI or an Array of Valid URIs": a target far
    /// longer than any identifier the broker stores is a valid object, in the
    /// single form and inside the array form.
    #[test]
    fn a_relationship_object_of_six_thousand_octets_parses_in_both_forms() {
        let target = long_target(6000);
        for object in [sonic_rs::json!(target), sonic_rs::json!(["urn:ngsi-ld:Stop:1", target])] {
            let attr: Attribute = sonic_rs::from_value(&sonic_rs::json!({"type": "Relationship", "object": object})).expect("a long object is a URI");
            let Attribute::Relationship(relationship) = attr else {
                panic!("expected Relationship");
            };
            assert!(
                relationship.object.read().is_some_and(|object| object.iter().any(|uri| uri.as_str() == target)),
                "the long target survives byte for byte"
            );
        }
    }
}
