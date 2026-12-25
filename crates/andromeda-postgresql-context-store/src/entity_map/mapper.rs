//! Row-to-domain conversions for Entity Map records.

use crate::{entity_map::lifecycle::MapControlRecord, error::ContextStoreError};
use andromeda_ngsi_ld_lexicon::identifier::{Identifier, IdentifierParseError};
use andromeda_ngsi_ld_model::entity_map::{EntityMap, EntityMapSource, EntityMapSourceError};
use andromeda_postgresql_stored_values::registry::UnknownCompactCode;
use indexmap::{IndexMap, IndexSet};
use thiserror::Error;

/// A stored Entity Map column that does not parse back into its domain type.
///
/// The broker only ever writes values it validated, so each variant is a column
/// holding something the broker never wrote.
#[derive(Debug, Error)]
pub enum StoredEntityMapError {
    /// The control record's request kind is not an assigned code.
    #[error("a stored entity map request kind is not an operation: {0}")]
    RequestKind(#[source] UnknownCompactCode),
    /// The control record's query digest is not 32 bytes.
    #[error("a stored entity map query digest is {0} bytes, not 32")]
    QueryDigestLength(usize),
    /// The control record's inputs digest is not 32 bytes.
    #[error("a stored entity map inputs digest is {0} bytes, not 32")]
    InputsDigestLength(usize),
    /// The control record's window digest is not 32 bytes.
    #[error("a stored entity map window digest is {0} bytes, not 32")]
    WindowDigestLength(usize),
    /// The control record sets some of its request columns but not all of them.
    #[error("a stored entity map records only part of its creating request")]
    PartialRequestRecord,
    /// An entry's entity identifier is not a URI.
    #[error("a stored entity map entry id is not a URI: {0}")]
    EntryId(#[source] IdentifierParseError),
    /// An entry's source is not an entity map source.
    #[error("a stored entity map entry source is not a source: {0}")]
    EntrySource(#[source] EntityMapSourceError),
    /// A link's registration identifier is not a URI.
    #[error("a stored entity map link registration is not a URI: {0}")]
    LinkRegistration(#[source] IdentifierParseError),
    /// A link's linked map identifier is not a URI.
    #[error("a stored linked entity map id is not a URI: {0}")]
    LinkedMap(#[source] IdentifierParseError),
}

/// Assemble a map from its control record and the child rows read for it.
pub(crate) fn rows_to_entity_map(
    id: Identifier,
    control: &MapControlRecord,
    entries: Vec<(String, String)>,
    links: Vec<(String, String)>,
) -> Result<EntityMap, ContextStoreError> {
    let request_fingerprint = control.request.fingerprint()?;
    let mut entity_map: IndexMap<Identifier, IndexSet<EntityMapSource>> = IndexMap::new();
    for (entity_id, source) in entries {
        let entity_id = entity_id.parse::<Identifier>().map_err(StoredEntityMapError::EntryId)?;
        let source = source.parse::<EntityMapSource>().map_err(StoredEntityMapError::EntrySource)?;
        entity_map.entry(entity_id).or_default().insert(source);
    }
    let mut linked_maps = IndexMap::new();
    for (registration_id, linked_map_id) in links {
        let registration_id = registration_id.parse::<Identifier>().map_err(StoredEntityMapError::LinkRegistration)?;
        let linked_map_id = linked_map_id.parse::<Identifier>().map_err(StoredEntityMapError::LinkedMap)?;
        linked_maps.insert(registration_id, linked_map_id);
    }
    Ok(EntityMap::builder()
        .id(id)
        .expires_at(control.expires_at)
        .entity_map(entity_map)
        .linked_maps(linked_maps)
        .request_fingerprint(request_fingerprint)
        .build())
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_map::{
            lifecycle::MapControlRecord,
            mapper::{StoredEntityMapError, rows_to_entity_map},
            request_record::RequestRecord,
        },
        error::ContextStoreError,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_map::EntityMapSource,
        entity_map_fingerprint::{MapRequestKind, QueryFingerprint, RequestFingerprint},
    };
    use chrono::Utc;

    fn control(request: RequestRecord) -> MapControlRecord {
        MapControlRecord {
            expires_at: Utc::now(),
            request,
        }
    }

    #[test]
    fn entries_regroup_by_entity_in_row_order_and_links_parse() {
        let fingerprint = RequestFingerprint::new(QueryFingerprint::new(MapRequestKind::QueryEntities, [9; 32]), [9; 32]);
        let map = rows_to_entity_map(
            "urn:ngsi-ld:EntityMap:1".parse().expect("valid URI"),
            &control(RequestRecord::of(Some(&fingerprint))),
            vec![
                ("urn:ngsi-ld:Vehicle:2".to_string(), "@none".to_string()),
                ("urn:ngsi-ld:Vehicle:1".to_string(), "@none".to_string()),
                ("urn:ngsi-ld:Vehicle:2".to_string(), "urn:ngsi-ld:csr:b".to_string()),
            ],
            vec![("urn:ngsi-ld:csr:b".to_string(), "urn:ngsi-ld:EntityMap:b".to_string())],
        )
        .expect("maps");
        let ids: Vec<&str> = map.entity_ids().map(Identifier::as_str).collect();
        pretty_assertions::assert_eq!(ids, vec!["urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:1"]);
        pretty_assertions::assert_eq!(
            map.entity_map
                .get(&"urn:ngsi-ld:Vehicle:2".parse::<Identifier>().expect("valid URI"))
                .map(|sources| sources.iter().collect::<Vec<_>>()),
            Some(vec![
                &EntityMapSource::Local,
                &EntityMapSource::Registration("urn:ngsi-ld:csr:b".parse().expect("valid URI"))
            ])
        );
        pretty_assertions::assert_eq!(map.linked_maps.len(), 1);
        pretty_assertions::assert_eq!(map.request_fingerprint, Some(fingerprint));
    }

    #[test]
    fn a_map_recorded_without_a_fingerprint_reads_back_without_one_and_a_partial_record_is_refused() {
        let map = rows_to_entity_map(
            "urn:ngsi-ld:EntityMap:1".parse().expect("valid URI"),
            &control(RequestRecord::of(None)),
            Vec::new(),
            Vec::new(),
        )
        .expect("maps");
        assert!(map.request_fingerprint.is_none());
        assert!(matches!(
            rows_to_entity_map(
                "urn:ngsi-ld:EntityMap:1".parse().expect("valid URI"),
                &control(RequestRecord {
                    kind: Some(1),
                    query_digest: None,
                    inputs_digest: None,
                    window_digest: None
                }),
                Vec::new(),
                Vec::new()
            ),
            Err(ContextStoreError::StoredEntityMap(StoredEntityMapError::PartialRequestRecord))
        ));
    }

    #[test]
    fn an_invalid_source_token_is_an_internal_error() {
        assert!(
            rows_to_entity_map(
                "urn:ngsi-ld:EntityMap:1".parse().expect("valid URI"),
                &control(RequestRecord::of(None)),
                vec![("urn:ngsi-ld:Vehicle:1".to_string(), "not a uri".to_string())],
                Vec::new(),
            )
            .is_err()
        );
    }
}
