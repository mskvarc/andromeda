//! Encoding semantic entity records into PostgreSQL bind columns.

use crate::entity_group::IndexedWrite;
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_invariant::{CommitInvariant, NameDictionary},
    discovery_change::DiscoveryChange,
    entity_mutation::EntityMutation,
    entity_version::EntityVersion,
    error::CommitError,
    hoisted_location::GeometryChange,
    precondition::Precondition,
    projected_attributes::ProjectedAttributes,
};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, geo_value::GeoValue};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
use andromeda_postgresql_context_store::{
    current_attribute::{
        hoisted_grain::HoistedGeometry,
        row_edit::{Ordinals, RowEdit},
        staged_grains::StagedGrains,
        staged_rows::StagedRows,
    },
    entity::{census::counted_members::CountedMembers, params::PreparedEntityColumns, staged_geometry::StagedGeometry, staged_scopes::StagedScopes},
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, attribute_kind_code::stored_attribute_kind, attribute_name_key::AttributeNameKey};
use std::collections::HashSet;

/// The binds of one fused entity statement: one entry per entity, and the
/// `current_attributes` rows and grains each entity's edit writes.
#[derive(Debug)]
pub(crate) struct EntityBinds<'a> {
    /// The parallel entity columns.
    pub(crate) entities: PreparedEntityColumns,
    /// The rows written whole, each naming its entity.
    pub(crate) rows: StagedRows<'a>,
    /// The grains an update moves or removes, and the entities it overwrites.
    pub(crate) grains: StagedGrains<'a>,
}

/// Build the binds of one fused entity statement, each entity of
/// `establishing` staged as setting its Temporal Evolution beside its current
/// state.
///
/// `keys` is the resolution of every name the writes project or store; one it
/// does not hold is an invariant failure, because the keys were minted from
/// these very writes in this transaction. An update that states the state it
/// replaces stages only what differs from it ([`RowEdit`]), stating the
/// ordinals of the rows it keeps as `ordinals` asks; an insert, or an update
/// that read nothing, stages every instance at its written position. Beside
/// each entity it stages the latest `observedAt` of the instances it stages:
/// the rows of an insert are every instance of the state its history records,
/// so a created Temporal Evolution is minted with the activity horizon that
/// history reaches. The batch keeps the members the census counts only when
/// every write in it does ([`StoredRow::counted`]).
pub(crate) fn columns_for<'a>(
    writes: &[IndexedWrite<'a>],
    keys: &NameKeys,
    establishing: &HashSet<Identifier>,
    ordinals: Ordinals,
) -> Result<EntityBinds<'a>, CommitError> {
    let mut columns = PreparedEntityColumns::with_capacity(writes.len());
    let mut rows = StagedRows::default();
    let mut grains = StagedGrains::default();
    let mut counted = CountedMembers::AsStored;
    for &(_, write) in writes {
        let record = write.entity.record().ok_or_else(|| {
            CommitError::from(CommitInvariant::MissingEntityRecord {
                entity: write.entity_id.as_ref().clone(), // clone: the error owns the entity it names
            })
        })?;
        let projection = &record.projection;
        let state = &record.state;
        let row = StoredRow::of(write);
        counted = counted.and(row.counted(record.discovery_change));
        columns.ids.push(write.entity_id.as_ref().clone()); // clone: the SQL column set owns identifiers borrowed from the writes.
        columns.push_entity_type_name_keys(key_array(&projection.types, |name| keys.entity_type(name), NameDictionary::EntityType)?);
        let attribute_keys = key_array(projection.attributes.names(), |name| keys.attribute(name), NameDictionary::AttributeName)?;
        columns.push_attribute_instances(instance_keys(&projection.attributes, &attribute_keys));
        columns.push_attribute_name_keys(attribute_keys);
        columns.scopes.push(StagedScopes::of(&projection.scopes));
        let edit = RowEdit::between(record.replaces.as_deref(), state, ordinals).map_err(|error| flatten_failure(&error))?;
        let edit_rows = edit.rows(keys).map_err(|error| flatten_failure(&error))?;
        columns
            .latest_observed_ats
            .push(edit_rows.iter().filter_map(|row| row.members.observed_at).max());
        let replaced_location = record.replaces.as_deref().and_then(EntityState::location_without_dataset_id);
        rows.push(
            write.entity_id.as_ref(),
            edit_rows,
            keys,
            row.hoisted(record.location_change, replaced_location),
        )
        .map_err(|error| CommitError::Persistence(PersistenceFailure::Unencodable.record(&error)))?;
        grains.push(write.entity_id.as_ref(), &edit, keys).map_err(|error| flatten_failure(&error))?;
        columns
            .push_location(row.staged(record.location_change, state.location_geometry()))
            .map_err(|error| CommitError::Persistence(PersistenceFailure::Unencodable.record(&error)))?;
        columns.location_expires_ats.push(projection.location_expires_at);
        columns.expires_ats.push(record.expires_at);
        columns.min_attribute_expires_ats.push(record.min_attribute_expires_at);
        columns.establishes_evolution.push(establishing.contains(write.entity_id.as_ref()));
    }
    columns.counted_members = counted;
    Ok(EntityBinds {
        entities: columns,
        rows,
        grains,
    })
}

/// The commit failure a state that does not flatten into rows is.
///
/// A name without a key is the dictionaries breaking their promise; any other
/// refusal is a state the write did not settle, which the rows cannot hold.
fn flatten_failure(error: &FlattenError) -> CommitError {
    match error {
        FlattenError::UnresolvedAttribute(_) => CommitError::Invariant(CommitInvariant::UnresolvedName(NameDictionary::AttributeName)),
        FlattenError::UnresolvedType(_) => CommitError::Invariant(CommitInvariant::UnresolvedName(NameDictionary::EntityType)),
        FlattenError::Unstamped(_)
        | FlattenError::UncommittedValue(_)
        | FlattenError::SeveralJsonLiterals(_)
        | FlattenError::TooManyInstances(_)
        | FlattenError::Json(_)
        | FlattenError::SubAttributeKeys(_) => CommitError::Persistence(PersistenceFailure::Unencodable.record(error)),
    }
}

/// What a write knows of the search row it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoredRow {
    /// An update that holds against the version it read: if it lands, the
    /// search row it rewrites is the projection of the state it replaces.
    AsRead,
    /// An insert, or an update that overwrites whatever is stored.
    Unknown,
}

impl StoredRow {
    /// What `write` knows of the row it writes.
    const fn of(write: &AtomicWrite) -> StoredRow {
        match (&write.entity, write.precondition) {
            (EntityMutation::Update(_), Precondition::UnchangedSince(_)) => StoredRow::AsRead,
            (
                EntityMutation::Update(_) | EntityMutation::Insert(_) | EntityMutation::Delete | EntityMutation::None,
                Precondition::None | Precondition::MustExist | Precondition::MustNotExist | Precondition::UnchangedSince(_),
            ) => StoredRow::Unknown,
        }
    }

    /// How the row stages the hoisted geometry: kept when the stored row is
    /// the one the write read and the write leaves the geometry as that row
    /// holds it, encoded otherwise. A kept geometry costs the statement
    /// nothing in proportion to its positions.
    fn staged<G>(self, change: GeometryChange, geometry: Option<G>) -> StagedGeometry<G> {
        match (self, change) {
            (StoredRow::AsRead, GeometryChange::Unchanged) => StagedGeometry::Kept,
            (StoredRow::AsRead, GeometryChange::Changed) | (StoredRow::Unknown, GeometryChange::Changed | GeometryChange::Unchanged) => {
                StagedGeometry::Written(geometry)
            }
        }
    }

    /// What the write states about the members the census counts: kept when
    /// the stored row is the one the write read and the write leaves the
    /// types and attribute instances discovery counts as the state it read
    /// held them.
    const fn counted(self, change: DiscoveryChange) -> CountedMembers {
        match (self, change) {
            (StoredRow::AsRead, DiscoveryChange::Unchanged) => CountedMembers::AsStored,
            (StoredRow::AsRead, DiscoveryChange::Changed) | (StoredRow::Unknown, DiscoveryChange::Changed | DiscoveryChange::Unchanged) => {
                CountedMembers::MayChange
            }
        }
    }

    /// What the write does to the written geometry of the hoisted row it
    /// stages, the replaced state having held its `location` instance without
    /// a `datasetId` as `replaced`: kept when the stored row is the one the
    /// write read, the write leaves the geometry unchanged, and the replaced
    /// instance held a `GeoJSON` geometry object (clause 4.7.1), which the
    /// stored row holds as written. One written as a JSON string (clause
    /// 4.7.2) left the row no geometry to keep.
    const fn hoisted(self, change: GeometryChange, replaced: Option<&GeoValue>) -> HoistedGeometry {
        match (self, change, replaced) {
            (StoredRow::AsRead, GeometryChange::Unchanged, Some(GeoValue::Geometry(_))) => HoistedGeometry::Kept,
            (StoredRow::AsRead, GeometryChange::Unchanged, Some(GeoValue::Encoded(_)) | None)
            | (StoredRow::AsRead | StoredRow::Unknown, GeometryChange::Changed, Some(GeoValue::Geometry(_) | GeoValue::Encoded(_)) | None)
            | (StoredRow::Unknown, GeometryChange::Unchanged, Some(GeoValue::Geometry(_) | GeoValue::Encoded(_)) | None) => HoistedGeometry::Written,
        }
    }
}

/// The dictionary keys `key` gives for `names`, in declaration order.
///
/// `dictionary` names the dictionary in the invariant failure a missing key
/// raises, so the failure says which dictionary broke its promise.
fn key_array<N, K>(names: &[N], key: impl Fn(&N) -> Option<K>, dictionary: NameDictionary) -> Result<Vec<K>, CommitError> {
    names
        .iter()
        .map(|name| key(name).ok_or(CommitError::Invariant(CommitInvariant::UnresolvedName(dictionary))))
        .collect()
}

/// The dictionary key and stored family code of every attribute instance:
/// each instance takes the key of the member that holds it, `keys` being the
/// members' keys in member order.
fn instance_keys(attributes: &ProjectedAttributes, keys: &[AttributeNameKey]) -> Vec<(AttributeNameKey, AttributeKind)> {
    attributes
        .members()
        .zip(keys)
        .flat_map(|((_, families), key)| families.iter().map(move |family| (*key, stored_attribute_kind(*family))))
        .collect()
}

/// Return update/delete version expectations aligned with grouped writes.
pub(crate) fn expectations(writes: &[IndexedWrite<'_>]) -> Vec<Option<EntityVersion>> {
    writes.iter().map(|(_, write)| write.precondition.expected_version()).collect()
}

#[cfg(test)]
mod tests {
    use crate::columns::{CommitInvariant, NameDictionary, columns_for, expectations};
    use andromeda_context_commit::{
        atomic_write::AtomicWrite,
        entity_mutation::EntityMutation,
        entity_record::{EntityRecord, SearchProjection},
        entity_version::EntityVersion,
        error::CommitError,
        precondition::Precondition,
        projected_attributes::ProjectedAttributes,
    };
    use andromeda_ngsi_ld_entity::{entity_state::EntityState, entity_types::EntityTypes};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        entity_type_name::EntityTypeName,
        identifier::Identifier,
        scope::path::ScopePath,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    };
    use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
    use andromeda_postgresql_context_store::{
        current_attribute::row_edit::Ordinals,
        entity::{census::counted_members::CountedMembers, staged_geometry::StagedGeometry},
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use chrono::Utc;
    use sonic_rs::{Value, json};
    use std::{collections::HashSet, sync::Arc};

    const VEHICLE: &str = "https://example.org/Vehicle";
    const SPEED: &str = "https://example.org/speed";
    const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";

    fn vehicle() -> EntityTypeName {
        VEHICLE.parse().expect("valid type name")
    }

    fn speed() -> AttributeName {
        SPEED.parse().expect("valid attribute name")
    }

    fn location() -> AttributeName {
        LOCATION.parse().expect("valid attribute name")
    }

    /// The keys of `types` and `attributes`.
    fn keys(types: Vec<(EntityTypeName, i32)>, attributes: Vec<(AttributeName, i32)>) -> NameKeys {
        NameKeys::new(
            ResolvedNames::from_pairs(attributes.into_iter().map(|(name, key)| (name, AttributeNameKey::from(key)))),
            ResolvedNames::from_pairs(types.into_iter().map(|(name, key)| (name, EntityTypeNameKey::from(key)))),
        )
    }

    /// The keys of the Vehicle type, `speed` and `location`.
    fn resolved() -> NameKeys {
        keys(vec![(vehicle(), 7)], vec![(speed(), 11), (location(), 13)])
    }

    /// The member `speed`, holding one Property instance.
    fn speed_attribute() -> ProjectedAttributes {
        let mut attributes = ProjectedAttributes::default();
        attributes.push(speed(), |_| [AttributeType::Property]);
        attributes
    }

    /// The default `location` of a test entity, as a longitude and latitude.
    type Located = Option<(f64, f64)>;

    /// A typed entity state, conveying a `location` Point when `location` is
    /// set, its instances stamped as a write settles them.
    fn vehicle_state(id: &str, location: Located) -> EntityState {
        let mut state = unstamped_vehicle_state(id, location);
        state.stamp_attribute_instants(None, SystemInstant::new(Utc::now()));
        state
    }

    /// The state [`vehicle_state`] gives, its instances carrying no system
    /// times.
    fn unstamped_vehicle_state(id: &str, location: Located) -> EntityState {
        let Some((longitude, latitude)) = location else {
            return EntityState::new(id.parse().expect("valid entity URI"), EntityTypes::one(vehicle()));
        };
        let document = json!([{
            "@id": id,
            "@type": [VEHICLE],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": longitude}, {"@value": latitude}]}]
                }]
            }]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    fn scoped_write(id: &str, scopes: Vec<&str>, location: Located) -> AtomicWrite {
        let projection = SearchProjection {
            types: vec![vehicle()],
            attributes: speed_attribute(),
            scopes: scopes.into_iter().map(|raw| raw.parse::<ScopePath>().expect("valid scope path")).collect(),
            location_expires_at: None,
        };
        AtomicWrite::builder()
            .entity_id(Arc::new(id.parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Update(EntityRecord::from_parts(
                Arc::new(vehicle_state(id, location)),
                projection,
                None,
                None,
            )))
            .build()
    }

    /// The key columns carry dictionary keys, never IRIs: the resolved key of
    /// every declared type and attribute name, in declaration order.
    #[test]
    fn types_and_attribute_names_are_encoded_as_their_dictionary_keys() {
        let writes = [scoped_write("urn:ngsi-ld:A", Vec::new(), None)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &resolved(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        pretty_assertions::assert_eq!(columns.entities.entity_type_name_keys[0].as_str(), "{7}");
        pretty_assertions::assert_eq!(columns.entities.attribute_name_keys[0].as_str(), "{11}");
        pretty_assertions::assert_eq!(columns.entities.attribute_instance_name_keys[0].as_str(), "{11}");
        pretty_assertions::assert_eq!(
            columns.entities.attribute_instance_kinds[0].as_str(),
            "{1}",
            "a Property is stored as family code 1"
        );
    }

    #[test]
    fn only_an_establishing_entity_is_staged_as_setting_its_evolution() {
        let writes = [scoped_write("urn:ngsi-ld:A", Vec::new(), None), scoped_write("urn:ngsi-ld:B", Vec::new(), None)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let establishing = HashSet::from(["urn:ngsi-ld:B".parse::<Identifier>().expect("valid entity URI")]);
        let columns = columns_for(&indexed, &resolved(), &establishing, Ordinals::Relative).expect("valid columns");
        pretty_assertions::assert_eq!(columns.entities.establishes_evolution, vec![false, true]);
    }

    /// A Property instance holding 1, observed at `observed_at` where one is
    /// given.
    fn property_observed_at(observed_at: Option<&str>) -> Value {
        let mut property = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]
        });
        if let Some(instant) = observed_at {
            property["https://uri.etsi.org/ngsi-ld/observedAt"] = json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": instant}]);
        }
        property
    }

    /// The create of the expanded entity `document`, its instances stamped as
    /// a write settles them.
    fn inserted(id: &str, document: &Value) -> AtomicWrite {
        let mut state = EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored entity decodes");
        state.stamp_attribute_instants(None, SystemInstant::new(Utc::now()));
        AtomicWrite::builder()
            .entity_id(Arc::new(id.parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Insert(EntityRecord::from_state(Arc::new(state)).expect("a projection")))
            .build()
    }

    /// The history of a create records every instance it stages, so the
    /// latest `observedAt` among them is the latest instant that history
    /// observes, and an Entity none of whose instances declares one stages
    /// none.
    #[test]
    fn the_latest_observed_instant_of_a_staged_entity_is_staged_beside_it() {
        let heading: AttributeName = "https://example.org/heading".parse().expect("valid attribute name");
        let observed = json!([{
            "@id": "urn:ngsi-ld:A",
            "@type": [VEHICLE],
            "https://example.org/speed": [property_observed_at(Some("2026-01-01T10:00:00Z"))],
            "https://example.org/heading": [property_observed_at(Some("2026-01-01T12:30:00Z"))]
        }]);
        let unobserved = json!([{
            "@id": "urn:ngsi-ld:B",
            "@type": [VEHICLE],
            "https://example.org/speed": [property_observed_at(None)]
        }]);
        let writes = [inserted("urn:ngsi-ld:A", &observed), inserted("urn:ngsi-ld:B", &unobserved)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let names = keys(vec![(vehicle(), 7)], vec![(speed(), 11), (heading, 17)]);
        let columns = columns_for(&indexed, &names, &HashSet::new(), Ordinals::Relative).expect("valid columns");
        let latest = "2026-01-01T12:30:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
        pretty_assertions::assert_eq!(columns.entities.latest_observed_ats, vec![Some(latest), None]);
    }

    /// The stored instance arrays are compared whole to decide whether a write
    /// rewrites the search row, so they are encoded in one canonical order
    /// whatever order the state listed its members in.
    #[test]
    fn attribute_instances_encode_in_one_canonical_order() {
        let colour: AttributeName = "https://example.org/colour".parse().expect("valid attribute name");
        let names = keys(vec![(vehicle(), 7)], vec![(speed(), 11), (colour.clone(), 3)]);
        let encode = |attributes: ProjectedAttributes| {
            let mut write = scoped_write("urn:ngsi-ld:A", Vec::new(), None);
            if let EntityMutation::Update(record) = &mut write.entity {
                record.projection.attributes = attributes;
            }
            let writes = [write];
            let indexed: Vec<_> = writes.iter().enumerate().collect();
            let columns = columns_for(&indexed, &names, &HashSet::new(), Ordinals::Relative).expect("valid columns");
            (
                columns.entities.attribute_instance_name_keys[0].as_str().to_owned(),
                columns.entities.attribute_instance_kinds[0].as_str().to_owned(),
            )
        };
        let mut forward_members = ProjectedAttributes::default();
        forward_members.push(speed(), |_| [AttributeType::Relationship, AttributeType::Property]);
        forward_members.push(colour.clone(), |_| [AttributeType::Property]);
        let mut backward_members = ProjectedAttributes::default();
        backward_members.push(colour, |_| [AttributeType::Property]);
        backward_members.push(speed(), |_| [AttributeType::Property, AttributeType::Relationship]);
        let forward = encode(forward_members);
        let backward = encode(backward_members);
        pretty_assertions::assert_eq!(forward, ("{3,11,11}".to_owned(), "{1,1,2}".to_owned()));
        pretty_assertions::assert_eq!(forward, backward);
    }

    /// A member that holds no attribute instance, like `scope`, is keyed for
    /// `attrs` and contributes nothing to the instance arrays.
    #[test]
    fn a_member_without_instances_is_keyed_but_not_counted() {
        let scope: AttributeName = "https://uri.etsi.org/ngsi-ld/scope".parse().expect("valid attribute name");
        let names = keys(vec![(vehicle(), 7)], vec![(speed(), 11), (scope.clone(), 5)]);
        let mut write = scoped_write("urn:ngsi-ld:A", Vec::new(), None);
        if let EntityMutation::Update(record) = &mut write.entity {
            record.projection.attributes.push(scope, |_| []);
        }
        let writes = [write];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &names, &HashSet::new(), Ordinals::Relative).expect("valid columns");
        pretty_assertions::assert_eq!(columns.entities.attribute_name_keys[0].as_str(), "{11,5}");
        pretty_assertions::assert_eq!(columns.entities.attribute_instance_name_keys[0].as_str(), "{11}");
    }

    /// The keys were minted from these very writes, so a name without one is
    /// a broken invariant rather than a value to default.
    #[test]
    fn a_name_the_dictionary_did_not_resolve_is_an_invariant_failure() {
        let writes = [scoped_write("urn:ngsi-ld:A", Vec::new(), None)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let refused = columns_for(&indexed, &NameKeys::default(), &HashSet::new(), Ordinals::Relative).expect_err("an unresolved name is refused");
        assert!(matches!(refused, CommitError::Invariant(_)), "{refused:?}");
        let types_only = keys(vec![(vehicle(), 7)], Vec::new());
        let refused = columns_for(&indexed, &types_only, &HashSet::new(), Ordinals::Relative).expect_err("an unresolved attribute name is refused");
        assert!(
            matches!(refused, CommitError::Invariant(CommitInvariant::UnresolvedName(NameDictionary::AttributeName))),
            "{refused:?}"
        );
    }

    /// Clause 4.18: the label path is what a `scopeQ` matches, the written
    /// text what reads back.
    #[test]
    fn scopes_are_encoded_as_ltree_paths_beside_their_written_text() {
        let writes = [scoped_write("urn:ngsi-ld:A", vec!["/a/b", "c"], None)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &resolved(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        let scopes = &columns.entities.scopes[0];
        pretty_assertions::assert_eq!(scopes.label_paths(), Some(r#"{"a.b","c"}"#));
        pretty_assertions::assert_eq!(scopes.written(), Some(r#"{"/a/b","c"}"#));
    }

    /// Each attribute instance of each state is one staged row, and a state
    /// without attributes stages none.
    #[test]
    fn each_attribute_instance_is_staged_as_one_row() {
        let writes = [
            scoped_write("urn:ngsi-ld:A", Vec::new(), Some((1.0, 2.0))),
            scoped_write("urn:ngsi-ld:B", Vec::new(), None),
            scoped_write("urn:ngsi-ld:C", Vec::new(), Some((3.0, 4.0))),
        ];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &resolved(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        pretty_assertions::assert_eq!(columns.rows.len(), 2);
    }

    /// The rows hold the state the write settled, so a state whose instances
    /// carry no system times is not written.
    #[test]
    fn an_unstamped_state_is_not_written() {
        let mut write = scoped_write("urn:ngsi-ld:A", Vec::new(), Some((1.0, 2.0)));
        if let EntityMutation::Update(record) = &mut write.entity {
            record.state = Arc::new(unstamped_vehicle_state("urn:ngsi-ld:A", Some((1.0, 2.0))));
        }
        let writes = [write];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let refused = columns_for(&indexed, &resolved(), &HashSet::new(), Ordinals::Relative).expect_err("an unstamped state is refused");
        assert!(matches!(refused, CommitError::Persistence(_)), "{refused:?}");
    }

    #[test]
    fn every_bind_column_remains_positionally_aligned() {
        let writes = [
            scoped_write("urn:ngsi-ld:A", vec!["/a"], Some((1.0, 2.0))),
            scoped_write("urn:ngsi-ld:B", Vec::new(), None),
            scoped_write("urn:ngsi-ld:C", vec!["/c"], Some((1.0, 2.0))),
        ];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &resolved(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        for length in [
            columns.entities.ids.len(),
            columns.entities.entity_type_name_keys.len(),
            columns.entities.attribute_name_keys.len(),
            columns.entities.attribute_instance_name_keys.len(),
            columns.entities.attribute_instance_kinds.len(),
            columns.entities.scopes.len(),
            columns.entities.locations.len(),
            columns.entities.location_expires_ats.len(),
            columns.entities.expires_ats.len(),
            columns.entities.min_attribute_expires_ats.len(),
            columns.entities.latest_observed_ats.len(),
        ] {
            pretty_assertions::assert_eq!(length, 3);
        }
        pretty_assertions::assert_eq!(
            columns.entities.locations.iter().map(|staged| staged.ewkb().is_some()).collect::<Vec<_>>(),
            vec![true, false, true],
            "the location is encoded from the state the record shares"
        );
    }

    /// An update of the state it read, whose record shares that state's
    /// location, replacing it under `precondition`.
    fn update_sharing_the_location(precondition: Precondition) -> AtomicWrite {
        let previous = Arc::new(vehicle_state("urn:ngsi-ld:A", Some((13.4, 52.5))));
        let current = Arc::new(EntityState::clone(&previous));
        AtomicWrite::builder()
            .entity_id(Arc::new("urn:ngsi-ld:A".parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Update(EntityRecord::replacing(&previous, current).expect("a projection")))
            .precondition(precondition)
            .build()
    }

    /// The resolution of the Vehicle type and of `location`.
    fn located_names() -> NameKeys {
        keys(vec![(vehicle(), 7)], vec![(location(), 13)])
    }

    /// Clause 5.6.2: an update that leaves `location` as the state it read held
    /// it, and holds against that version, stages the geometry as kept (no
    /// EWKB is encoded or bound, so the statement never re-projects it).
    #[test]
    fn an_update_holding_against_its_read_keeps_an_unchanged_geometry() {
        let writes = [update_sharing_the_location(Precondition::UnchangedSince(EntityVersion::new(1, 1)))];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        pretty_assertions::assert_eq!(columns.entities.locations, vec![StagedGeometry::Kept]);
    }

    /// An update that overwrites whatever is stored cannot know the stored row
    /// holds the geometry it read, so it writes the geometry.
    #[test]
    fn an_unconditional_update_writes_even_an_unchanged_geometry() {
        let writes = [update_sharing_the_location(Precondition::MustExist)];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        assert!(columns.entities.locations[0].ewkb().is_some(), "{:?}", columns.entities.locations);
    }

    /// A Point at 13.4, 52.5 as the `GeoJSON` vocabulary node expansion keeps
    /// (clause 4.7.1).
    fn point_node() -> Value {
        json!({
            "@type": ["https://purl.org/geojson/vocab#Point"],
            "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 13.4}, {"@value": 52.5}]}]
        })
    }

    /// The same Point written as a JSON string (clause 4.7.2).
    fn point_text() -> Value {
        json!({"@value": r#"{"type":"Point","coordinates":[13.4,52.5]}"#})
    }

    /// A Vehicle whose default `location` holds `value`, observed at
    /// `observed_at` where one is given, its instances stamped as a write
    /// settles them.
    fn located_vehicle(value: &Value, observed_at: Option<&str>) -> Arc<EntityState> {
        let mut location = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [value]
        });
        if let Some(instant) = observed_at {
            location["https://uri.etsi.org/ngsi-ld/observedAt"] = json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": instant}]);
        }
        let document = json!([{"@id": "urn:ngsi-ld:A", "@type": [VEHICLE], LOCATION: [location]}]);
        let mut state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes");
        state.stamp_attribute_instants(None, SystemInstant::new(Utc::now()));
        Arc::new(state)
    }

    /// The hoisted geometry each row of the update of `previous` into
    /// `current`, holding under `precondition`, stages, beside whether the
    /// location row keeps its geometry.
    fn staged_hoisted_geometries(
        previous: &Arc<EntityState>,
        current: Arc<EntityState>,
        precondition: Precondition,
    ) -> (Vec<StagedGeometry<Vec<u8>>>, Vec<bool>) {
        let writes = [AtomicWrite::builder()
            .entity_id(Arc::new("urn:ngsi-ld:A".parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Update(EntityRecord::replacing(previous, current).expect("a projection")))
            .precondition(precondition)
            .build()];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        (
            columns.rows.hoisted_geometries().to_vec(),
            columns.entities.locations.iter().map(StagedGeometry::is_kept).collect(),
        )
    }

    /// Restating the default `location` (clause 4.5.5) with a new
    /// `observedAt` rewrites its row, but an update holding against its read
    /// whose replaced instance held the same geometry as a `GeoJSON` object
    /// keeps the geometry the hoisted row holds and encodes none.
    #[test]
    fn a_location_unchanged_since_the_read_is_kept_on_its_hoisted_row() {
        let previous = located_vehicle(&point_node(), None);
        let current = located_vehicle(&point_node(), Some("2026-01-01T00:00:00Z"));
        pretty_assertions::assert_eq!(
            staged_hoisted_geometries(&previous, current, Precondition::UnchangedSince(EntityVersion::new(1, 1))),
            (vec![StagedGeometry::Kept], vec![true])
        );
    }

    /// Clause 4.7.2: the hoisted row of a `location` written as a JSON string
    /// holds no geometry, so the same geometry written as an object next is
    /// encoded onto the row, though the location row keeps its own.
    #[test]
    fn a_location_turned_from_a_string_into_a_geometry_is_written_on_its_hoisted_row() {
        let previous = located_vehicle(&point_text(), None);
        let current = located_vehicle(&point_node(), None);
        let (staged, location_kept) = staged_hoisted_geometries(&previous, current, Precondition::UnchangedSince(EntityVersion::new(1, 1)));
        assert!(
            matches!(staged.as_slice(), [StagedGeometry::Written(Some(ewkb))] if !ewkb.is_empty()),
            "{staged:?}"
        );
        pretty_assertions::assert_eq!(location_kept, vec![true]);
    }

    /// An overwrite cannot know the stored row holds the geometry it read,
    /// so it writes the geometry onto the hoisted row.
    #[test]
    fn an_overwrite_writes_the_location_on_its_hoisted_row() {
        let previous = located_vehicle(&point_node(), None);
        let current = located_vehicle(&point_node(), Some("2026-01-01T00:00:00Z"));
        let (staged, location_kept) = staged_hoisted_geometries(&previous, current, Precondition::None);
        assert!(
            matches!(staged.as_slice(), [StagedGeometry::Written(Some(ewkb))] if !ewkb.is_empty()),
            "{staged:?}"
        );
        pretty_assertions::assert_eq!(location_kept, vec![false]);
    }

    /// An update that states the state it read stages only what differs from
    /// it: restating that state stages no row and no grain.
    #[test]
    fn an_update_of_the_state_it_read_stages_no_row() {
        let writes = [update_sharing_the_location(Precondition::UnchangedSince(EntityVersion::new(1, 1)))];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        assert!(columns.rows.is_empty(), "{:?}", columns.rows);
        assert!(columns.grains.is_empty(), "{:?}", columns.grains);
    }

    /// An attribute the update removes is staged as a grain to delete, under
    /// its dictionary key, and nothing is written whole.
    #[test]
    fn an_update_removing_an_attribute_stages_its_grain() {
        let previous = Arc::new(vehicle_state("urn:ngsi-ld:A", Some((13.4, 52.5))));
        let current = Arc::new(vehicle_state("urn:ngsi-ld:A", None));
        let writes = [AtomicWrite::builder()
            .entity_id(Arc::new("urn:ngsi-ld:A".parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Update(EntityRecord::replacing(&previous, current).expect("a projection")))
            .precondition(Precondition::UnchangedSince(EntityVersion::new(1, 1)))
            .build()];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        let columns = columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative).expect("valid columns");
        assert!(columns.rows.is_empty(), "{:?}", columns.rows);
        pretty_assertions::assert_eq!(columns.grains.len(), 1);
        let unresolved =
            columns_for(&indexed, &keys(vec![(vehicle(), 7)], Vec::new()), &HashSet::new(), Ordinals::Relative).expect_err("the removed name has no key");
        assert!(
            matches!(
                unresolved,
                CommitError::Invariant(CommitInvariant::UnresolvedName(NameDictionary::AttributeName))
            ),
            "{unresolved:?}"
        );
    }

    /// The census of a batch of `writes`, as its columns state it.
    fn counted_members(writes: &[AtomicWrite]) -> CountedMembers {
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        columns_for(&indexed, &located_names(), &HashSet::new(), Ordinals::Relative)
            .expect("valid columns")
            .entities
            .counted_members
    }

    /// Clause 5.6.2: an update holding against its read that leaves every
    /// type and attribute instance as the state it read held them changes
    /// nothing the census counts.
    #[test]
    fn an_update_holding_against_its_read_keeps_the_counted_members() {
        let writes = [update_sharing_the_location(Precondition::UnchangedSince(EntityVersion::new(1, 1)))];
        pretty_assertions::assert_eq!(counted_members(&writes), CountedMembers::AsStored);
    }

    /// An update that overwrites whatever is stored cannot know the stored row
    /// holds the members it read, so the census counts what it changes.
    #[test]
    fn an_unconditional_update_may_change_the_counted_members() {
        let writes = [update_sharing_the_location(Precondition::None)];
        pretty_assertions::assert_eq!(counted_members(&writes), CountedMembers::MayChange);
    }

    /// One write of the batch that removes an attribute instance changes a
    /// count, so the whole batch is counted.
    #[test]
    fn one_counted_change_in_a_batch_counts_the_batch() {
        let previous = Arc::new(vehicle_state("urn:ngsi-ld:B", Some((13.4, 52.5))));
        let removing = AtomicWrite::builder()
            .entity_id(Arc::new("urn:ngsi-ld:B".parse::<Identifier>().expect("valid entity URI")))
            .entity(EntityMutation::Update(
                EntityRecord::replacing(&previous, Arc::new(vehicle_state("urn:ngsi-ld:B", None))).expect("a projection"),
            ))
            .precondition(Precondition::UnchangedSince(EntityVersion::new(1, 1)))
            .build();
        let writes = [update_sharing_the_location(Precondition::UnchangedSince(EntityVersion::new(1, 1))), removing];
        pretty_assertions::assert_eq!(counted_members(&writes), CountedMembers::MayChange);
    }

    /// A create counts every Entity it adds.
    #[test]
    fn a_create_may_change_the_counted_members() {
        let document = json!([{"@id": "urn:ngsi-ld:A", "@type": [VEHICLE]}]);
        pretty_assertions::assert_eq!(counted_members(&[inserted("urn:ngsi-ld:A", &document)]), CountedMembers::MayChange);
    }

    #[test]
    fn only_versioned_preconditions_bind_an_expected_version() {
        let read = EntityVersion::new(3, 7);
        let writes = [
            AtomicWrite::builder()
                .entity_id(Arc::new("urn:ngsi-ld:A".parse::<Identifier>().expect("valid entity URI")))
                .entity(EntityMutation::Delete)
                .precondition(Precondition::UnchangedSince(read))
                .build(),
            AtomicWrite::builder()
                .entity_id(Arc::new("urn:ngsi-ld:B".parse::<Identifier>().expect("valid entity URI")))
                .entity(EntityMutation::Delete)
                .precondition(Precondition::MustExist)
                .build(),
        ];
        let indexed: Vec<_> = writes.iter().enumerate().collect();
        pretty_assertions::assert_eq!(expectations(&indexed), vec![Some(read), None]);
    }
}
