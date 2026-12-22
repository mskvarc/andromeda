//! What a history row stores beside its value, keyed as current state keys it.
//!
//! An observation's metadata ([`ObservationMetadata`]) is admitted into the
//! committed model when the observation is read, so it is keyed as it is: the
//! names it mentions are minted with the rest of the statement batch's
//! ([`mention`]), then [`HistoryMembers::keyed`] makes the members a row binds.
//! A read goes the other way: the keys every row of one read holds are looked
//! up once, then [`HistoryMembers::metadata`] rebuilds the metadata.
//!
//! A sub-attribute's `createdAt` and `modifiedAt` are never stored: history
//! records the system times of the instance alone (clause 5.2.5), so every
//! element's are NULL.

use crate::{error::TemporalStoreError, stored_history_error::StoredHistoryError};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, reference::NgsiLdReference, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_model::temporal::observation_metadata::{MetadataMembers, ObservationMetadata};
use andromeda_postgresql_attribute_instance::{
    assemble::{AssemblyError, sub_attributes},
    flatten::{FlattenError, push_elements},
    name_keys::{HeldKeys, KeyNames, MentionedNames, NameKeys},
    sub_attribute::SubAttributeElement,
};
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
use cefact_units::UnitCode;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// The members a history row stores beside its value, every name held as its
/// dictionary key. All absent for an observation without metadata and for a
/// tombstone.
#[derive(Debug, Default, PartialEq)]
pub struct HistoryMembers {
    /// `entity_type_names` key of `valueType`.
    pub value_type_key: Option<EntityTypeNameKey>,
    /// `entity_type_names` keys of `objectType`, in written order.
    pub object_type_keys: Vec<EntityTypeNameKey>,
    /// `unitCode`.
    pub unit_code: Option<UnitCode>,
    /// `expiresAt` (clause 4.22).
    pub expires_at: Option<DateTime<Utc>>,
    /// The sub-attributes as elements in pre-order, their system times NULL.
    pub sub_attributes: Vec<SubAttributeElement>,
}

/// An observation's metadata that has no stored members.
#[derive(Debug, Error)]
pub enum HistoryMembersError {
    /// A sub-attribute does not flatten: a name has no key, or a value is not
    /// in its committed spelling.
    #[error(transparent)]
    Flatten(#[from] FlattenError),
    /// A `valueType` or `objectType` IRI has no dictionary key.
    #[error("the type '{0}' has no dictionary key")]
    UnresolvedType(NgsiLdReference),
}

/// Add every name the stored members of `metadata` hold as a key to
/// `mentioned`.
pub fn mention(metadata: &ObservationMetadata, mentioned: &mut MentionedNames) {
    let members = metadata.members();
    mentioned
        .types
        .extend(members.value_type.iter().chain(&members.object_types).map(EntityTypeName::from));
    mentioned.collect(&members.sub_attributes);
}

impl HistoryMembers {
    /// The members a row stores of the unit `metadata` declares alone, for a
    /// row whose other members are never keyed.
    #[must_use]
    pub fn unit_alone(metadata: Option<&ObservationMetadata>) -> HistoryMembers {
        HistoryMembers {
            unit_code: metadata.and_then(|metadata| metadata.members().unit_code),
            ..HistoryMembers::default()
        }
    }

    /// The members a row stores of what `metadata` says of the value alone: its
    /// unit, and its `valueType` held as its key in `keys`.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryMembersError::UnresolvedType`] when the `valueType` has
    /// no key in `keys`.
    pub fn of_the_value(metadata: Option<&ObservationMetadata>, keys: &NameKeys) -> Result<HistoryMembers, HistoryMembersError> {
        Ok(HistoryMembers {
            value_type_key: metadata
                .and_then(|metadata| metadata.members().value_type.as_ref())
                .map(|reference| type_key(reference, keys))
                .transpose()?,
            ..HistoryMembers::unit_alone(metadata)
        })
    }

    /// The members a row stores of `metadata`, every name held as its key in
    /// `keys`.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryMembersError`] when a name has no key in `keys`, or a
    /// sub-attribute is not in its committed spelling.
    pub fn keyed(metadata: &ObservationMetadata, keys: &NameKeys) -> Result<HistoryMembers, HistoryMembersError> {
        let members = metadata.members();
        let type_key = |reference: &NgsiLdReference| type_key(reference, keys);
        let mut sub_attributes = Vec::new();
        push_elements(&members.sub_attributes, 0, keys, &mut sub_attributes, &mut |_| Ok(()))?;
        Ok(HistoryMembers {
            value_type_key: members.value_type.as_ref().map(type_key).transpose()?,
            object_type_keys: members.object_types.iter().map(type_key).collect::<Result<_, _>>()?,
            unit_code: members.unit_code,
            expires_at: members.expires_at.map(NgsiLdDateTime::get),
            sub_attributes,
        })
    }

    /// Add every key the members hold to `held`.
    pub fn collect_keys(&self, held: &mut HeldKeys) {
        held.types.extend(self.value_type_key.iter().chain(&self.object_type_keys).copied());
        held.collect_elements(&self.sub_attributes);
    }

    /// The metadata of an observation, every key read back through `names`;
    /// `None` when the row stores none.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::StoredHistory`] when a key has no name in
    /// `names`, or the elements break an invariant of the stored layout.
    pub fn metadata(self, names: &KeyNames) -> Result<Option<ObservationMetadata>, TemporalStoreError> {
        let HistoryMembers {
            value_type_key,
            object_type_keys,
            unit_code,
            expires_at,
            sub_attributes: elements,
        } = self;
        let type_name = |key: EntityTypeNameKey| names.type_name(key).cloned().ok_or(AssemblyError::UnknownType(key));
        let value_type = value_type_key.map(type_name).transpose().map_err(stored_members)?;
        let object_types = object_type_keys
            .into_iter()
            .map(type_name)
            .collect::<Result<Vec<_>, _>>()
            .map_err(stored_members)?;
        let expires_at = expires_at.map(NgsiLdDateTime::normalise).transpose().map_err(StoredHistoryError::ExpiresAt)?;
        Ok(ObservationMetadata::new(MetadataMembers {
            expires_at,
            unit_code,
            value_type,
            object_types,
            sub_attributes: sub_attributes(elements, names).map_err(stored_members)?,
        }))
    }
}

/// The key `keys` holds for the type `reference`.
fn type_key(reference: &NgsiLdReference, keys: &NameKeys) -> Result<EntityTypeNameKey, HistoryMembersError> {
    // clone: the error outlives the borrowed type reference it names.
    keys.type_name(reference).ok_or_else(|| HistoryMembersError::UnresolvedType(reference.clone()))
}

/// The store fault of members that do not assemble.
fn stored_members(error: AssemblyError) -> StoredHistoryError {
    StoredHistoryError::Members(Box::new(error))
}

#[cfg(test)]
mod tests {
    use crate::history_members::{HistoryMembers, mention};
    use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, reference::NgsiLdReference};
    use andromeda_ngsi_ld_model::temporal::observation_metadata::ObservationMetadata;
    use andromeda_postgresql_attribute_instance::{
        name_keys::{KeyNames, MentionedNames, NameKeys},
        name_resolution::distinct,
        stored_value::StoredValue,
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};

    /// The expanded IRI of an NGSI-LD core term, leaked so a `json!` member
    /// name can borrow it past the statement that builds it.
    fn ngsi(term: &str) -> &'static str {
        format!("https://uri.etsi.org/ngsi-ld/{term}").leak()
    }

    /// The expanded IRI of an example term, leaked as [`ngsi`] is.
    fn ex(term: &str) -> &'static str {
        format!("https://ex.org/{term}").leak()
    }

    fn date_time(text: &str) -> Value {
        json!([{"@value": text, "@type": ngsi("DateTime")}])
    }

    /// `instance` with the members of `extra` added.
    fn with(mut instance: Value, extra: &Value) -> Value {
        if let (Some(members), Some(extra)) = (instance.as_object_mut(), extra.as_object()) {
            for (name, value) in extra {
                members.insert(name, value.clone());
            }
        }
        instance
    }

    /// One sub-attribute of every family, each holding `nested`.
    fn every_family(nested: &Value) -> Value {
        let property = |family: &str, members: Value| json!([with(with(json!({"@type": [ngsi(family)]}), &members), nested)]);
        json!({
            ex("accuracy"): property("Property", json!({
                ngsi("hasValue"): [{"@value": 0.5}],
                ngsi("unitCode"): [{"@value": "MTR"}],
                ngsi("observedAt"): date_time("2026-01-01T00:00:00.500Z")
            })),
            ex("where"): property("GeoProperty", json!({
                ngsi("hasValue"): [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 13.5}, {"@value": 52.25}]}],
                    "https://purl.org/geojson/vocab#bbox": [{"@list": [{"@value": 13.5}, {"@value": 52.25}, {"@value": 13.5}, {"@value": 52.25}]}]
                }]
            })),
            ex("source"): property("Relationship", json!({
                ngsi("hasObject"): [{"@id": "urn:ngsi-ld:Sensor:1"}],
                ngsi("hasObjectType"): [{"@id": ex("Sensor")}]
            })),
            ex("label"): property("LanguageProperty", json!({
                ngsi("hasLanguageMap"): [{"@value": "schnell", "@language": "de"}, {"@value": "fast", "@language": "en"}]
            })),
            ex("mode"): property("VocabProperty", json!({ngsi("hasVocab"): [{"@id": ex("cruise")}]})),
            ex("raw"): property("JsonProperty", json!({ngsi("hasJSON"): [{"@type": "@json", "@value": {"a": [1, 2.5]}}]})),
            ex("steps"): property("ListProperty", json!({ngsi("hasValueList"): [{"@list": [{"@value": 1}, {"@value": "two"}]}]})),
            ex("stops"): property("ListRelationship", json!({
                ngsi("hasObjectList"): [{"@list": [{ngsi("hasObject"): [{"@id": "urn:ngsi-ld:Stop:1"}]}]}]
            }))
        })
    }

    /// Every family two levels deep: each sub-attribute of [`every_family`]
    /// holds a `method` sub-attribute of its own.
    fn nested_every_family() -> Value {
        every_family(&json!({ex("method"): [{"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": "gps"}]}]}))
    }

    /// The metadata of an instance of `attribute`, of `family`, carrying
    /// `members` beside its value.
    fn metadata(attribute: &str, family: &str, members: &Value) -> ObservationMetadata {
        let attribute: AttributeName = attribute.parse().expect("an attribute name");
        let instance = with(json!({"@type": [ngsi(family)]}), members);
        let document = InstanceDocument::from_slice(&attribute, &sonic_rs::to_vec(&instance).expect("JSON")).expect("expanded members");
        ObservationMetadata::admit(document.into_parts())
            .expect("the members are committed")
            .expect("the members are metadata")
    }

    /// Keys for every name `metadata` mentions, numbered from 1 in sorted
    /// order, and the names behind them.
    fn dictionary(metadata: &ObservationMetadata) -> (NameKeys, KeyNames) {
        let mut mentioned = MentionedNames::default();
        mention(metadata, &mut mentioned);
        let MentionedNames { attributes, types } = distinct(mentioned);
        let attributes: Vec<(AttributeName, AttributeNameKey)> =
            attributes.into_iter().zip(1..).map(|(name, key)| (name, AttributeNameKey::from(key))).collect();
        let types: Vec<_> = types.into_iter().zip(1..).map(|(name, key)| (name, EntityTypeNameKey::from(key))).collect();
        let names = KeyNames::from_pairs(
            attributes.iter().map(|(name, key)| (*key, name.clone())),
            types.iter().map(|(name, key)| (*key, NgsiLdReference::from(name))),
        );
        (NameKeys::new(ResolvedNames::from_pairs(attributes), ResolvedNames::from_pairs(types)), names)
    }

    /// The members `metadata` stores, and the metadata they read back as.
    fn round_trip(metadata: &ObservationMetadata) -> (HistoryMembers, Option<ObservationMetadata>) {
        let (keys, names) = dictionary(metadata);
        let members = HistoryMembers::keyed(metadata, &keys).expect("every name has a key");
        let stored = HistoryMembers::keyed(metadata, &keys).expect("every name has a key");
        let read = stored.metadata(&names).expect("the members assemble");
        (members, read)
    }

    /// The expanded members `metadata` renders as.
    fn rendered(metadata: Option<&ObservationMetadata>) -> Value {
        sonic_rs::to_string(&metadata.cloned().map(InstanceDocument::from))
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("metadata writes")
    }

    #[test]
    fn observation_metadata_round_trips_through_the_typed_columns() {
        let members = with(
            json!({
                ngsi("hasValue"): [{"@value": 55.5}],
                ngsi("hasValueType"): [{"@id": ex("Speed")}],
                ngsi("unitCode"): [{"@value": "KMH"}],
                ngsi("expiresAt"): date_time("2030-01-01T00:00:00Z"),
                ngsi("ngsildproof"): [{
                    "@type": [ngsi("Property")],
                    ngsi("hasValue"): [{
                        "@type": ["https://w3id.org/security#DataIntegrityProof"],
                        "http://purl.org/dc/terms/created": [{"@type": "http://www.w3.org/2001/XMLSchema#dateTime", "@value": "2025-01-27T21:02:24.50Z"}],
                        "https://w3id.org/security#verificationMethod": [{"@id": "https://example.edu/issuers/565049#key"}],
                        "https://w3id.org/security#cryptosuite": [{"@type": "https://w3id.org/security#cryptosuiteString", "@value": "eddsa-rdfc-2022"}],
                        "https://w3id.org/security#proofPurpose": [{"@id": "https://w3id.org/security#assertionMethod"}],
                        "https://w3id.org/security#proofValue": [{"@type": "https://w3id.org/security#multibase", "@value": "z3XrH3"}],
                        "https://w3id.org/security#nonce": [{"@value": "n"}]
                    }],
                    ngsi("entityIdSealed"): [{"@value": "urn:ngsi-ld:Vehicle:1"}],
                    ngsi("entityTypeSealed"): [{"@id": ex("Vehicle")}]
                }]
            }),
            &nested_every_family(),
        );
        let written = metadata(ex("speed"), "Property", &members);
        let (stored, read) = round_trip(&written);
        assert!(stored.value_type_key.is_some() && stored.unit_code.is_some() && stored.expires_at.is_some());
        pretty_assertions::assert_eq!(stored.sub_attributes.len(), 17, "eight families, each with its method, and a seal");
        assert!(
            stored
                .sub_attributes
                .iter()
                .any(|element| matches!(element.members.value, StoredValue::Proof(_))),
            "the seal is stored typed"
        );
        pretty_assertions::assert_eq!(rendered(read.as_ref()), rendered(Some(&written)));

        let owner = json!({
            ngsi("hasObject"): [{"@id": "urn:ngsi-ld:Person:1"}],
            ngsi("hasObjectType"): [{"@id": ex("A")}, {"@id": ex("B")}]
        });
        let written = metadata(ex("owner"), "Relationship", &owner);
        let (stored, read) = round_trip(&written);
        pretty_assertions::assert_eq!(stored.object_type_keys.len(), 2);
        pretty_assertions::assert_eq!(rendered(read.as_ref()), rendered(Some(&written)));
    }

    /// Clause 5.2.5: history records the system times of the instance alone.
    #[test]
    fn sub_attribute_system_times_are_not_stored() {
        let stamped = json!({
            ngsi("hasValue"): [{"@value": 1}],
            ex("accuracy"): [{
                "@type": [ngsi("Property")],
                ngsi("hasValue"): [{"@value": 0.5}],
                ngsi("createdAt"): date_time("2024-01-01T00:00:00Z"),
                ngsi("modifiedAt"): date_time("2024-01-02T00:00:00Z"),
                ex("method"): [{
                    "@type": [ngsi("Property")],
                    ngsi("hasValue"): [{"@value": "gps"}],
                    ngsi("createdAt"): date_time("2024-01-01T00:00:00Z")
                }]
            }]
        });
        let written = metadata(ex("speed"), "Property", &stamped);
        let (stored, _) = round_trip(&written);
        pretty_assertions::assert_eq!(stored.sub_attributes.len(), 2);
        assert!(
            stored
                .sub_attributes
                .iter()
                .all(|element| element.created_at.is_none() && element.modified_at.is_none()),
            "{:?}",
            stored.sub_attributes
        );
    }

    #[test]
    fn an_observation_without_metadata_stores_no_element() {
        let stored = HistoryMembers::unit_alone(None);
        pretty_assertions::assert_eq!(stored, HistoryMembers::default());
        assert!(stored.metadata(&KeyNames::default()).expect("nothing to assemble").is_none());
    }

    /// A row whose other members are never keyed keeps the unit alone.
    #[test]
    fn the_unit_alone_is_the_unit_and_nothing_else() {
        let written = metadata(
            ex("speed"),
            "Property",
            &json!({ngsi("hasValue"): [{"@value": 1}], ngsi("unitCode"): [{"@value": "KMH"}], ngsi("hasValueType"): [{"@id": ex("Speed")}]}),
        );
        let stored = HistoryMembers::unit_alone(Some(&written));
        assert!(stored.unit_code.is_some());
        pretty_assertions::assert_eq!(stored.value_type_key, None);
    }
}
