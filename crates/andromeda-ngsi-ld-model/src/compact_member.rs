//! Decoding one member of a compact node into the typed value the model holds
//! for it.
//!
//! Every member the model types (an identifier, a `DateTime`, a reference, a
//! language map, an `objectList`) is decoded by that type's own decoding, so
//! a member read from a compact node becomes exactly what the same member of a
//! decoded document becomes.
//!
//! An identifier or a reference whose writer held it typed (an entity's `id`,
//! a `datasetId`, an `instanceId`, a Relationship's object, as compaction
//! writes them) is the URI the node carries, taken without parsing its text:
//! that text is the URI's stored spelling, which decodes as the same URI.

use crate::entity_type::EntityTypeValue;
use andromeda_ngsi_ld_lexicon::{
    identifier::{Identifier, IdentifierParseError},
    uri::Uri,
};
use andromeda_ngsi_ld_query::dataset_selector::{DatasetSelector, DatasetSelectorError};
use andromeda_ngsi_ld_representation::compact_node::CompactNode;
use serde::de::{DeserializeOwned, Error as DeserializeError};
use serde_json::Error as JsonError;

/// Decode `node` as a `T`.
///
/// # Errors
///
/// Returns the decoding's own error for a node that is no `T`.
pub(crate) fn decoded<'n, T: DeserializeOwned, N: CompactNode<'n>>(node: N) -> Result<T, JsonError> {
    node.decoded()
}

/// Decode `node` as an identifier: the URI it carries, held to the
/// identifier bound, or its text decoded.
///
/// # Errors
///
/// As [`decoded`].
pub(crate) fn decoded_identifier<'n, N: CompactNode<'n>>(node: N) -> Result<Identifier, JsonError> {
    match node.stored_uri() {
        Some(uri) => stored_identifier(uri).map_err(JsonError::custom),
        None => node.decoded(),
    }
}

/// Decode `node` as a `datasetId`: the URI it carries, held to the
/// identifier bound, or its text decoded, where `@none` names the default
/// instance (clause 4.5.5).
///
/// # Errors
///
/// As [`decoded`].
pub(crate) fn decoded_dataset_selector<'n, N: CompactNode<'n>>(node: N) -> Result<DatasetSelector, JsonError> {
    match node.stored_uri() {
        Some(uri) => stored_identifier(uri)
            .map(DatasetSelector::Id)
            .map_err(|refusal| JsonError::custom(DatasetSelectorError::InvalidIdentifier(refusal))),
        None => node.decoded(),
    }
}

/// Decode `node` as the `type` of an entity: the entity type names its writer
/// checked, one or an array of them, or its text decoded.
///
/// # Errors
///
/// As [`decoded`].
pub(crate) fn decoded_entity_type<'n, N: CompactNode<'n>>(node: N) -> Result<EntityTypeValue, JsonError> {
    if let Some(name) = node.checked_type_name() {
        // clone: the typed member owns its name, the writer keeps the checked one
        return Ok(EntityTypeValue::Single(name.clone()));
    }
    node.checked_type_names()
        .map_or_else(|| node.decoded(), |names| Ok(EntityTypeValue::Multiple(names)))
}

/// The identifier a carried URI is, refused as its text would be.
fn stored_identifier(uri: &Uri) -> Result<Identifier, IdentifierParseError> {
    // clone: the typed member owns its identifier, the writer keeps the URI
    Identifier::try_from(uri.clone()).map_err(IdentifierParseError::TooLong)
}

#[cfg(test)]
mod tests {
    use crate::{attribute::object_list::RelationshipObjectList, compact_member::decoded};
    use andromeda_json_literal::piece::JsonPiece;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use cefact_units::UnitCode;
    use serde_json::{Value, json, value::RawValue};

    /// The text of `value` as raw JSON, the way a request hands it over.
    fn written(value: &Value) -> Box<RawValue> {
        RawValue::from_string(value.to_string()).expect("the fixture is JSON")
    }

    #[test]
    fn a_unit_code_member_decodes_from_its_string() {
        let member = written(&json!("CEL"));
        let invalid = written(&json!("not a code"));
        assert!(decoded::<UnitCode, _>(JsonPiece::new(&member)).is_ok());
        assert!(decoded::<UnitCode, _>(JsonPiece::new(&invalid)).is_err());
    }

    #[test]
    fn null_is_no_value() {
        let null = written(&Value::Null);
        assert!(decoded::<Identifier, _>(JsonPiece::new(&null)).is_err());
        assert!(decoded::<RelationshipObjectList, _>(JsonPiece::new(&null)).is_err());
    }
}
