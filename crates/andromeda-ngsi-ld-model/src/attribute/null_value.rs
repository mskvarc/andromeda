//! Whether an attribute instance holds its family's NGSI-LD Null in place of
//! its value (ETSI GS CIM 009 clause 4.5.0).
//!
//! The Null is never data (clause 5.5.4), so an instance holding it is a
//! deletion: the object form clause 5.8.6 reports a deleted attribute in when
//! a `datasetId`, the system attributes or a previous value are reported with
//! it, and clause 4.5.7 records a deleted instance in.

use crate::attribute::{
    geo_property_value::GeoPropertyValue,
    instance::Attribute,
    language_property::{LanguageMapKey, LanguageMapValue},
    one_or_many::OneOrMany,
};
use andromeda_ngsi_ld_representation::{compact_node::CompactNode, string_literal::is_null_string};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::is_ngsi_ld_null;

impl Attribute {
    /// Whether the instance's value member is the NGSI-LD Null its family is
    /// deleted by: the Null itself under `value`, `object`, `vocab` and
    /// `json`, the array of the one Null under `valueList` and `objectList`,
    /// and the language map holding it under `@none` alone. Under `value` and
    /// `valueList`, which have no type mapping, the Null may be a value object,
    /// the form compaction writes it in under a default language (JSON-LD 1.1
    /// API section 6.3.2), which the reading holds in the keyword spelling
    /// whatever alias of `@value` it was written under; under the `@json`
    /// term `json` a value object is JSON data. A value member held as
    /// written for the JSON-LD processor is no Null to the typed read.
    #[must_use]
    pub fn holds_ngsi_ld_null(&self) -> bool {
        match self {
            Attribute::Property(property) => property.value.read().is_some_and(|value| is_null_string(value.literal().piece())),
            Attribute::GeoProperty(geo_property) => matches!(geo_property.value.read(), Some(GeoPropertyValue::Null(_))),
            Attribute::Relationship(relationship) => relationship.object.read().is_some_and(|object| is_only_null(object, |uri| uri.as_str())),
            Attribute::VocabProperty(vocab_property) => vocab_property.vocab.read().is_some_and(|vocab| is_only_null(vocab, |term| term.as_str())),
            Attribute::JsonProperty(json_property) => json_property.json.read().is_some_and(|json| json.piece().is_ngsi_ld_null()),
            Attribute::LanguageProperty(language_property) => language_property.language_map.read().is_some_and(|map| {
                map.len() == 1
                    && matches!(
                        map.get(&LanguageMapKey::None),
                        Some(LanguageMapValue::Single(text)) if is_ngsi_ld_null(text)
                    )
            }),
            Attribute::ListProperty(list_property) => list_property
                .value_list
                .read()
                .is_some_and(|values| matches!(values.as_slice(), [only] if is_null_string(only.literal().piece()))),
            Attribute::ListRelationship(list_relationship) => list_relationship
                .object_list
                .read()
                .is_some_and(|list| matches!(list.as_slice(), [only] if is_ngsi_ld_null(only.as_str()))),
        }
    }
}

/// Whether `values` hold the Null and nothing else.
fn is_only_null<T>(values: &OneOrMany<T>, text: impl Fn(&T) -> &str) -> bool {
    match values {
        OneOrMany::One(value) => is_ngsi_ld_null(text(value)),
        OneOrMany::Many(values) => matches!(values.as_slice(), [only] if is_ngsi_ld_null(text(only))),
    }
}

#[cfg(test)]
mod tests {
    use crate::attribute::instance::Attribute;
    use andromeda_json_literal::piece::JsonPiece;
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
    };
    use serde_json::{Value, json, value::RawValue};
    use std::error::Error;

    /// The one instance `instance` reads as.
    fn instance(instance: &Value) -> Result<Attribute, Box<dyn Error>> {
        let text = RawValue::from_string(instance.to_string())?;
        Attribute::from_node("member", JsonPiece::new(&text)).map_err(|error| format!("{error:?}").into())
    }

    /// Clause 4.5.0 and the family clauses: each family's deletion encoding,
    /// with and without what clause 5.8.6 reports beside it.
    #[test]
    fn every_family_holding_its_deletion_encoding_holds_the_null() -> Result<(), Box<dyn Error>> {
        for written in [
            json!({"type": "Property", "value": "urn:ngsi-ld:null"}),
            json!({"type": "GeoProperty", "value": "urn:ngsi-ld:null"}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:a"}),
            json!({"type": "VocabProperty", "vocab": "urn:ngsi-ld:null"}),
            json!({"type": "JsonProperty", "json": "urn:ngsi-ld:null"}),
            json!({"type": "LanguageProperty", "languageMap": {"@none": "urn:ngsi-ld:null"}}),
            json!({"type": "ListProperty", "valueList": ["urn:ngsi-ld:null"], "createdAt": "2026-01-01T00:00:00Z"}),
            json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:null"]}),
        ] {
            assert!(instance(&written)?.holds_ngsi_ld_null(), "{written}");
        }
        Ok(())
    }

    /// JSON-LD 1.1 API section 6.3.2: under a default language compaction
    /// writes the Null of `value` and `valueList` as a value object, which is
    /// the Null; under the `@json` term `json` the value object is data.
    #[test]
    fn a_value_object_holding_the_null_is_the_null_where_no_type_mapping_makes_it_data() -> Result<(), Box<dyn Error>> {
        let value_object = json!({"@value": "urn:ngsi-ld:null"});
        for written in [
            json!({"type": "Property", "value": value_object}),
            json!({"type": "ListProperty", "valueList": [value_object]}),
            json!({"type": "GeoProperty", "value": value_object}),
        ] {
            assert!(instance(&written)?.holds_ngsi_ld_null(), "{written}");
        }
        let json_data = json!({"type": "JsonProperty", "json": value_object});
        assert!(!instance(&json_data)?.holds_ngsi_ld_null(), "{json_data}");
        Ok(())
    }

    /// JSON-LD 1.1 section 4.1.6: a term aliasing `@value` is that keyword, so
    /// a value object written under the alias holds the Null as the one
    /// written under the keyword does, whatever context the instance is
    /// asked of after it is read.
    #[test]
    fn a_value_object_under_an_alias_of_value_holding_the_null_is_the_null() -> Result<(), Box<dyn Error>> {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("val", "@value");
        aliases.alias("lng", "@language");
        let none = ContainerTerms::none();
        let reading = ContextReading::new(&aliases, &none);
        for written in [
            json!({"type": "Property", "value": {"val": "urn:ngsi-ld:null"}}),
            json!({"type": "Property", "value": {"val": "urn:ngsi-ld:null", "lng": "fr"}}),
            json!({"type": "ListProperty", "valueList": [{"val": "urn:ngsi-ld:null"}]}),
        ] {
            let text = RawValue::from_string(written.to_string())?;
            let read = Attribute::from_node("member", reading.read(JsonPiece::new(&text))).map_err(|error| format!("{error:?}"))?;
            assert!(read.holds_ngsi_ld_null(), "{written}");
        }
        let data = json!({"type": "Property", "value": {"val": "urn:ngsi-ld:null"}});
        assert!(!instance(&data)?.holds_ngsi_ld_null(), "{data} read under no alias");
        Ok(())
    }

    /// Data, and the Null beside data, is no deletion.
    #[test]
    fn an_instance_holding_data_holds_no_null() -> Result<(), Box<dyn Error>> {
        for written in [
            json!({"type": "Property", "value": 5}),
            json!({"type": "Property", "value": {"street": "urn:ngsi-ld:null"}}),
            json!({"type": "Property", "value": "https://uri.etsi.org/ngsi-ld/null"}),
            json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:a"}),
            json!({"type": "VocabProperty", "vocab": "Tower"}),
            json!({"type": "JsonProperty", "json": {"a": "urn:ngsi-ld:null"}}),
            json!({"type": "LanguageProperty", "languageMap": {"en": "urn:ngsi-ld:null"}}),
            json!({"type": "ListProperty", "valueList": [1, 2]}),
            json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:Person:a"]}),
        ] {
            assert!(!instance(&written)?.holds_ngsi_ld_null(), "{written}");
        }
        Ok(())
    }
}
