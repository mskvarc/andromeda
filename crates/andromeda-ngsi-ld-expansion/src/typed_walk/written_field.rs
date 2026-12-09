//! The compact node each typed field of the compact model is expanded from.
//!
//! A field is expanded as the member its serialization writes, so each field
//! names the node its serialization stands for: the text of a field written as
//! one bare string, the instant of an instant member, and the JSON text the
//! field serializes to for anything else (an array, a value object, a map).

use crate::decline::Decline;
use andromeda_ngsi_ld_entity::geo_value::EncodedGeometry;
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, entity_type_name::EntityTypeName, identifier::Identifier, uri::Uri};
use andromeda_ngsi_ld_model::{
    attribute::{language_property::LanguageMap, merge_value::LanguageMapPatch, object_list::RelationshipObjectList, one_or_many::OneOrMany, patched::Patched},
    entity_type::EntityTypeValue,
    formed_string::FormedString,
    scope_member::ScopeMember,
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use cefact_units::UnitCode;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::value::{RawValue, to_raw_value};

/// The node a typed field is expanded from.
#[derive(Debug)]
pub(crate) enum FieldNode<'a> {
    /// A field written as one bare string: the text it holds.
    String(&'a str),
    /// An instant member: the instant, which the expanded value holds as it
    /// is.
    Instant(DateTime<Utc>),
    /// Any other field: the JSON text it serializes to.
    Json(Box<RawValue>),
}

impl FieldNode<'_> {
    /// The node of the JSON text `field` serializes to.
    ///
    /// # Errors
    ///
    /// Declines a field that does not serialize as JSON.
    fn serialized<T: Serialize + ?Sized>(field: &T) -> Result<FieldNode<'static>, Decline> {
        written_text(field).map(FieldNode::Json)
    }
}

/// The JSON text `value` serializes to, held without being read back: the
/// serializer writes JSON text only.
///
/// # Errors
///
/// Declines a value that does not serialize as JSON.
pub(crate) fn written_text<T: Serialize + ?Sized>(value: &T) -> Result<Box<RawValue>, Decline> {
    to_raw_value(value).map_err(|_| Decline::CompactSerialization)
}

/// A typed field of the compact model the walk expands.
pub(crate) trait WrittenField {
    /// The node the field is expanded from, standing for the JSON its
    /// serialization writes.
    ///
    /// # Errors
    ///
    /// Declines a field that does not serialize as JSON.
    fn node(&self) -> Result<FieldNode<'_>, Decline>;
}

impl WrittenField for str {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        Ok(FieldNode::String(self))
    }
}

impl<T: WrittenField + ?Sized> WrittenField for &T {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        (**self).node()
    }
}

/// Fields written as the string their `as_str` spells.
macro_rules! written_as_str {
    ($($field:ty),+ $(,)?) => {
        $(
            impl WrittenField for $field {
                fn node(&self) -> Result<FieldNode<'_>, Decline> {
                    Ok(FieldNode::String(self.as_str()))
                }
            }
        )+
    };
}

written_as_str!(CoercedTerm, EncodedGeometry, EntityTypeName, Identifier, UnitCode, Uri);

impl WrittenField for DateTime<Utc> {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        Ok(FieldNode::Instant(*self))
    }
}

impl<T: WrittenField + Serialize> WrittenField for FormedString<T> {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        match self {
            FormedString::Bare(value) => value.node(),
            FormedString::ValueObject { .. } => FieldNode::serialized(self),
        }
    }
}

impl<T: WrittenField + Serialize> WrittenField for OneOrMany<T> {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        match self {
            OneOrMany::One(value) => value.node(),
            OneOrMany::Many(_) => FieldNode::serialized(self),
        }
    }
}

impl WrittenField for EntityTypeValue {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        match self {
            EntityTypeValue::Single(name) => name.node(),
            EntityTypeValue::Multiple(_) => FieldNode::serialized(self),
        }
    }
}

impl<T: WrittenField> WrittenField for Patched<T> {
    fn node(&self) -> Result<FieldNode<'_>, Decline> {
        match self {
            Patched::Set(value) => value.node(),
            Patched::Null => Ok(FieldNode::String(NULL_URI.as_str())),
        }
    }
}

/// Fields written as the JSON text they serialize to, whatever they hold.
macro_rules! written_serialized {
    ($($field:ty),+ $(,)?) => {
        $(
            impl WrittenField for $field {
                fn node(&self) -> Result<FieldNode<'_>, Decline> {
                    FieldNode::serialized(self)
                }
            }
        )+
    };
}

written_serialized!(LanguageMap, LanguageMapPatch, RelationshipObjectList, ScopeMember);

#[cfg(test)]
mod tests {
    use crate::typed_walk::written_field::{FieldNode, WrittenField};
    use andromeda_ngsi_ld_entity::geo_value::EncodedGeometry;
    use andromeda_ngsi_ld_lexicon::{
        coerced_term::CoercedTerm,
        entity_type_name::EntityTypeName,
        identifier::Identifier,
        time::rendering::instant_text,
        uri::Uri,
    };
    use andromeda_ngsi_ld_model::{
        attribute::{
            language_property::{LanguageMap, LanguageMapValue},
            merge_value::LanguageMapPatch,
            object_list::RelationshipObjectList,
            one_or_many::OneOrMany,
            patched::Patched,
        },
        entity_type::EntityTypeValue,
        formed_string::FormedString,
        scope_member::ScopeMember,
    };
    use andromeda_ngsi_ld_representation::string_literal::StringForm;
    use cefact_units::UnitCode;
    use chrono::{DateTime, TimeZone, Utc};
    use serde::Serialize;
    use serde_json::Value;
    use std::fmt::Debug;

    /// The JSON value the node of `field` stands for: the string it holds,
    /// the instant spelled, or the JSON text read.
    fn node_value<F: WrittenField + ?Sized>(field: &F) -> Value {
        match field.node().expect("the field names a node") {
            FieldNode::String(text) => Value::String(text.to_owned()),
            FieldNode::Instant(instant) => Value::String(instant_text(instant)),
            FieldNode::Json(text) => serde_json::from_str(text.get()).expect("the node's text is JSON"),
        }
    }

    /// Whether the node of `field` holds no JSON text.
    fn writes_no_text<F: WrittenField + ?Sized>(field: &F) -> bool {
        matches!(field.node().expect("the field names a node"), FieldNode::String(_) | FieldNode::Instant(_))
    }

    /// The node of `field` stands for the JSON its serialization writes.
    fn assert_node_is_serialization<F: WrittenField + Serialize + Debug + ?Sized>(field: &F) {
        let serialized: Value = serde_json::from_str(&serde_json::to_string(field).expect("the field serializes")).expect("JSON");
        pretty_assertions::assert_eq!(node_value(field), serialized, "{field:?}");
    }

    /// The node of `field` stands for its serialization, and holds no JSON
    /// text exactly when `bare_string` says the field is written as one bare
    /// string.
    fn assert_node_and_form<F: WrittenField + Serialize + Debug>(field: &F, bare_string: bool) {
        assert_node_is_serialization(field);
        pretty_assertions::assert_eq!(writes_no_text(field), bare_string, "{field:?}");
    }

    /// The URI `text` spells.
    fn uri(text: &str) -> Uri {
        text.parse().expect("a URI")
    }

    /// A whole-second instant.
    fn instant() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 30, 0).single().expect("a valid instant")
    }

    #[test]
    fn a_string_typed_field_is_the_string_it_holds() {
        let identifier: Identifier = "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier");
        let term: CoercedTerm = "Celsius".parse().expect("a term");
        let type_name: EntityTypeName = "Vehicle".parse().expect("a type name");
        let unit = UnitCode::from_code("CEL").expect("a unit code");
        let encoded = EncodedGeometry::parse(r#"{"type":"Point","coordinates":[1,2]}"#.to_owned()).expect("a geometry");
        assert_node_is_serialization(&identifier);
        assert_node_is_serialization(&term);
        assert_node_is_serialization(&type_name);
        assert_node_is_serialization(&unit);
        assert_node_is_serialization(&encoded);
        assert_node_is_serialization(&uri("https://example.org/caf\u{e9}"));
        assert_node_is_serialization("Property");
        assert!(writes_no_text(&identifier) && writes_no_text(&encoded) && writes_no_text("Property"));
    }

    /// A field written bare is the string it holds; one written as a value
    /// object, an array or a map is the JSON text it serializes to.
    #[test]
    fn a_field_written_bare_is_its_string_and_any_other_form_its_json_text() {
        let unit = UnitCode::from_code("CEL").expect("a unit code");
        let bare = FormedString::new(unit, StringForm::Bare);
        let value_object = FormedString::new(unit, StringForm::ValueObject);
        let one = OneOrMany::One(uri("urn:ngsi-ld:Vehicle:1"));
        let many = OneOrMany::Many(vec![uri("urn:ngsi-ld:Vehicle:1"), uri("urn:ngsi-ld:Vehicle:2")]);
        let single = EntityTypeValue::Single("Vehicle".parse().expect("a type name"));
        let multiple = EntityTypeValue::Multiple(vec!["Vehicle".parse().expect("a type name"), "Car".parse().expect("a type name")]);
        assert_node_and_form(&bare, true);
        assert_node_and_form(&value_object, false);
        assert_node_and_form(&one, true);
        assert_node_and_form(&many, false);
        assert_node_and_form(&single, true);
        assert_node_and_form(&multiple, false);
    }

    /// Clause 5.5.12: a merge removes a value by the NGSI-LD Null string.
    #[test]
    fn a_patched_field_is_the_value_it_sets_or_the_null_string() {
        let set: Patched<CoercedTerm> = Patched::Set("Celsius".parse().expect("a term"));
        let removed: Patched<CoercedTerm> = Patched::Null;
        assert_node_is_serialization(&set);
        assert_node_is_serialization(&removed);
        assert!(writes_no_text(&set) && writes_no_text(&removed));
        pretty_assertions::assert_eq!(node_value(&Patched::Set(instant())), Value::String("2026-01-01T12:30:00Z".to_owned()));
        pretty_assertions::assert_eq!(node_value(&Patched::<DateTime<Utc>>::Null), Value::String("urn:ngsi-ld:null".to_owned()));
    }

    #[test]
    fn an_instant_is_the_string_the_broker_spells_it_with() {
        assert!(writes_no_text(&instant()));
        pretty_assertions::assert_eq!(node_value(&instant()), Value::String(instant_text(instant())));
    }

    #[test]
    fn a_structured_field_is_the_json_text_it_serializes_to() {
        let map: LanguageMap = serde_json::from_str(r#"{"en":"red","de":["rot","rote"]}"#).expect("a language map");
        let untagged = LanguageMapPatch::Untagged(LanguageMapValue::Single("red".to_owned()));
        let objects = RelationshipObjectList(vec![uri("urn:ngsi-ld:Vehicle:1")]);
        let scope: ScopeMember = serde_json::from_str(r#"["/a","/b/c"]"#).expect("a scope");
        assert_node_is_serialization(&map);
        assert_node_is_serialization(&LanguageMapPatch::Map(map.clone()));
        assert_node_is_serialization(&untagged);
        assert_node_is_serialization(&objects);
        assert_node_is_serialization(&scope);
        assert!(!writes_no_text(&map) && !writes_no_text(&objects) && !writes_no_text(&scope));
    }
}
