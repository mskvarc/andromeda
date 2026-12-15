//! The geospatial members a write holds only as a `GeoProperty` (Table
//! 5.2.4-1), as a request reaches the rule through the entity service:
//! however the member is spelled, and in a simplified merge only once the
//! fragment takes the types the target holds. A fragment naming no `type`
//! keeps a `GeoProperty` the target holds one, its String the geometry it
//! encodes (clauses 5.6.4, 5.6.17 and 4.7.2).

use crate::{
    EntityService,
    admission_fixture::{admitted_context, admitted_written},
    change_notifier::{ChangeNotifier, SubscriptionMatching},
    entity_validation_reason::EntityValidationReason,
    error::EntityError,
    in_memory_service::in_memory_service,
    in_memory_store::InMemoryStore,
    merge_fragment::MergeFragmentError,
    merge_options::MergeOptions,
    write_kind::{CreateEntity, MergeEntity, PartialUpdateAttribute},
    write_target::WriteTarget,
};
use andromeda_context_commit::{committer::ContextCommitter, registration_fence::RegistrationFence};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::{
    admission::written_families::WrittenFamilies,
    expanded_value_name::ExpandedValueName,
    family_value::FamilyValue,
    node_id::NodeId,
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    attribute::{instance::AttributeValue, member_reading::MemberReading, merge_member::MergeMember},
    entity::{Entity, EntityPatch},
    request_body::RequestBody,
};
use andromeda_ngsi_ld_representation::{compact_key_admission::compact_key_error::CompactKeyError, merge_representation::MergeRepresentation};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use sonic_rs::{JsonValueTrait, Value, json};
use std::sync::Arc;

/// The Vehicle every case writes.
const VEHICLE_ID: &str = "urn:ngsi-ld:Vehicle:geo-1";

/// The Vehicle's identifier.
fn vehicle_id() -> Identifier {
    VEHICLE_ID.parse().expect("an identifier")
}

/// An entity service over an empty in-memory store, and the store.
fn service_and_store() -> (EntityService, Arc<InMemoryStore>) {
    let store = Arc::new(InMemoryStore::default());
    let service = in_memory_service(
        &store,
        Arc::clone(&store) as Arc<dyn ContextCommitter>,
        ChangeNotifier::new(None, SubscriptionMatching::Absent),
    );
    (service, store)
}

/// The refusal a creation of the Vehicle carrying `member` as `node` under
/// `context` gets.
async fn refused_creation(member: &str, node: &Value, context: &ContextSpec) -> EntityError {
    let (service, _store) = service_and_store();
    let entity: Entity<AttributeValue> = sonic_rs::from_value(&json!({"id": VEHICLE_ID, "type": "Vehicle", member: node})).expect("the payload decodes");
    service
        .write_admission()
        .admit_entity_write::<CreateEntity>(&entity, &admitted_context(&service, context).await, WrittenFamilies::Final)
        .await
        .expect_err("the creation is refused")
}

/// Assert `error` refuses `location` as a Property.
fn assert_location_as_a_property(error: &EntityError) {
    let EntityError::Validation(reason) = error else {
        panic!("not a validation refusal: {error:?}");
    };
    let refusal = reason.to_string();
    assert!(refusal.contains("'location' must be a GeoProperty, not a Property"), "{refusal}");
}

/// The user `@context` aliasing `loc` to the core `location`.
fn aliasing_context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(r#"{"loc": "https://uri.etsi.org/ngsi-ld/location"}"#).expect("the aliasing context is JSON"))
}

#[tokio::test]
async fn location_written_as_a_property_under_its_core_term_is_refused() {
    let error = refused_creation("location", &json!({"type": "Property", "value": "somewhere"}), &ContextSpec::core_only()).await;
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn location_written_as_a_concise_property_is_refused() {
    let error = refused_creation("location", &json!("somewhere"), &ContextSpec::core_only()).await;
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn location_written_as_a_property_under_the_core_prefix_is_refused() {
    let error = refused_creation(
        "ngsi-ld:location",
        &json!({"type": "Property", "value": "somewhere"}),
        &ContextSpec::core_only(),
    )
    .await;
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn location_written_as_a_property_under_its_iri_is_refused() {
    let error = refused_creation(
        properties::LOCATION.as_str(),
        &json!({"type": "Property", "value": "somewhere"}),
        &ContextSpec::core_only(),
    )
    .await;
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn location_written_as_a_property_under_a_user_term_aliasing_it_is_refused() {
    let error = refused_creation("loc", &json!({"type": "Property", "value": "somewhere"}), &aliasing_context()).await;
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn location_written_as_a_geo_property_under_a_user_term_aliasing_it_is_admitted() {
    let (service, _store) = service_and_store();
    let entity: Entity<AttributeValue> = sonic_rs::from_value(&json!({
        "id": VEHICLE_ID,
        "type": "Vehicle",
        "loc": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}}
    }))
    .expect("the payload decodes");
    service
        .write_admission()
        .admit_entity_write::<CreateEntity>(&entity, &admitted_context(&service, &aliasing_context()).await, WrittenFamilies::Final)
        .await
        .expect("a GeoProperty");
}

/// Merge `fragment` into the stored Vehicle located at (13.4, 52.5), in the
/// simplified representation, admitting it first as the transport does before
/// it forwards anything; the stored Vehicle node or the refusal.
async fn simplified_merge_into_located_vehicle(fragment: &Value, located: bool) -> Result<Value, EntityError> {
    let (service, store) = service_and_store();
    let mut vehicle = json!({"id": VEHICLE_ID, "type": "Vehicle", "speed": {"type": "Property", "value": 42}});
    if located {
        vehicle["location"] = json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}});
    }
    let created = admitted_written::<CreateEntity>(&service, vehicle, &ContextSpec::core_only()).await;
    service
        .create(&ContextTarget::Live, &vehicle_id(), created, RegistrationFence::Unfenced)
        .await
        .expect("the create lands");
    let patch: EntityPatch<MergeMember> = sonic_rs::from_value(fragment).expect("a merge fragment");
    let context = admitted_context(&service, &ContextSpec::core_only()).await;
    let admitted = service
        .write_admission()
        .admit_entity_write::<MergeEntity>(&patch, &context, WrittenFamilies::from(MergeRepresentation::Simplified))
        .await?;
    let options = MergeOptions {
        representation: MergeRepresentation::Simplified,
        ..MergeOptions::default()
    };
    service
        .merge(&ContextTarget::Live, WriteTarget::new(&vehicle_id(), None), &patch, admitted, &context, options)
        .await?;
    let (state, _version) = store.stored(&vehicle_id()).expect("the Vehicle is stored");
    let encoded = sonic_rs::to_string(&state.as_ref())
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the state encodes");
    Ok(encoded.get(0).cloned().unwrap_or(encoded))
}

/// Table 6.5.3.4-1 gives the bare value the `GeoProperty` type the target
/// holds, and clause 4.7.2 admits a geometry written as a JSON string as its
/// value.
#[tokio::test]
async fn a_simplified_merge_of_a_string_geometry_into_a_held_location_keeps_it_a_geo_property() {
    let encoded = json!({"type": "Point", "coordinates": [2.35, 48.85]}).to_string();
    let node = simplified_merge_into_located_vehicle(&json!({"location": encoded}), true)
        .await
        .expect("the merge lands");
    let location = &node[properties::LOCATION.as_str()][0];
    pretty_assertions::assert_eq!(location["@type"], json!([AttributeType::GeoProperty.iri().as_str()]), "{node}");
}

/// A target holding no `location` leaves the bare value the Property the
/// concise reading of clause 4.5.2.3 gives it, which Table 5.2.4-1 refuses.
#[tokio::test]
async fn a_simplified_merge_of_a_bare_text_into_an_unlocated_vehicle_is_refused() {
    let error = simplified_merge_into_located_vehicle(&json!({"location": "nowhere"}), false)
        .await
        .expect_err("a Property location");
    assert_location_as_a_property(&error);
}

#[tokio::test]
async fn a_normalized_merge_of_location_as_a_relationship_is_refused_before_anything_is_merged() {
    let (service, _store) = service_and_store();
    let patch: EntityPatch<MergeMember> =
        sonic_rs::from_value(&json!({"location": {"type": "Relationship", "object": "urn:ngsi-ld:Place:1"}})).expect("a merge fragment");
    let error = service
        .write_admission()
        .admit_entity_write::<MergeEntity>(&patch, &admitted_context(&service, &ContextSpec::core_only()).await, WrittenFamilies::Final)
        .await
        .expect_err("a Relationship location");
    let EntityError::Validation(reason) = error else {
        panic!("not a validation refusal: {error:?}");
    };
    assert!(reason.to_string().contains("not a Relationship"), "{reason}");
}

#[tokio::test]
async fn the_refusal_is_the_models_typed_refusal_naming_the_family_written() {
    let error = refused_creation(
        "observationSpace",
        &json!({"type": "Relationship", "object": "urn:ngsi-ld:Place:1"}),
        &ContextSpec::core_only(),
    )
    .await;
    let EntityError::Validation(EntityValidationReason::Refused(refusal)) = error else {
        panic!("not the model's refusal: {error:?}");
    };
    let EntityRefusal::NotAGeoProperty { attribute, family } = *refusal else {
        panic!("not the geospatial member refusal: {refusal:?}");
    };
    pretty_assertions::assert_eq!(attribute.as_str(), properties::OBSERVATION_SPACE.as_str());
    pretty_assertions::assert_eq!(family, AttributeType::Relationship);
}

/// How a fragment is written onto the stored Vehicle.
#[derive(Clone, Copy, Debug)]
enum FragmentWrite {
    /// Partial Attribute Update (clause 5.6.4).
    PartialUpdate,
    /// Merge Entity with a normalized fragment (clause 5.6.17).
    Merge,
}

/// The body `@context` naming the foreign member `plotName`.
fn naming_context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(r#"{"plotName": "https://ex.org/plotName"}"#).expect("the naming context is JSON"))
}

/// The expanded name of the attribute `attribute` under [`naming_context`].
fn expanded(attribute: &str) -> String {
    match attribute {
        "location" => properties::LOCATION.as_str().to_owned(),
        other => format!("https://uri.etsi.org/ngsi-ld/default-context/{other}"),
    }
}

/// Write `fragment` onto the attribute `key` names of a Vehicle holding
/// `location` and `footprint` as `GeoProperty` and `note` as a Property, under
/// `context`, as the transport reads and writes it; the value the Vehicle then
/// holds under the expanded name `name`, or the refusal.
async fn written_onto_vehicle(write: FragmentWrite, context: &ContextSpec, key: &str, name: &str, fragment: &Value) -> Result<FamilyValue, EntityError> {
    let (service, store) = service_and_store();
    let point = json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}});
    let vehicle = json!({"id": VEHICLE_ID, "type": "Vehicle", "location": point, "footprint": point, "note": {"type": "Property", "value": "kept"}});
    let created = admitted_written::<CreateEntity>(&service, vehicle, &ContextSpec::core_only()).await;
    service
        .create(&ContextTarget::Live, &vehicle_id(), created, RegistrationFence::Unfenced)
        .await
        .expect("the create lands");
    let context = admitted_context(&service, context).await;
    let id = vehicle_id();
    let target = WriteTarget::new(&id, None);
    match write {
        FragmentWrite::PartialUpdate => {
            let attribute: AttributeName = key.parse().expect("a valid attribute name");
            let text = fragment.to_string();
            let mut member = MergeMember::from_fragment_node(key, context.terms().reading().read(JsonPiece::new(&text))).expect("the fragment decodes");
            service
                .read_untyped_geometries(&ContextTarget::Live, &id, [(key, &mut member)], &context)
                .await?;
            let admitted = service
                .write_admission()
                .admit_attribute_write::<PartialUpdateAttribute>(&attribute, &member, &context)
                .await?;
            service
                .partial_update_attr(&ContextTarget::Live, target, admitted, RegistrationFence::Unfenced)
                .await?;
        }
        FragmentWrite::Merge => {
            let text = format!(r#"{{"{key}": {fragment}}}"#);
            let mut patch = EntityPatch::<MergeMember>::from_request_text(text.as_bytes(), context.terms().reading()).expect("a merge fragment");
            service
                .read_untyped_patch_geometries(&ContextTarget::Live, &id, &mut patch, MergeRepresentation::Normalized, &context)
                .await?;
            let admitted = service
                .write_admission()
                .admit_entity_write::<MergeEntity>(&patch, &context, WrittenFamilies::Final)
                .await?;
            service
                .merge(&ContextTarget::Live, target, &patch, admitted, &context, MergeOptions::default())
                .await?;
        }
    }
    let (state, _version) = store.stored(&id).expect("the Vehicle is stored");
    let (_, instance) = state
        .attributes()
        .get(name)
        .and_then(|instances| instances.default_instance())
        .expect("the attribute is held");
    Ok(instance.value().clone())
}

/// A Polygon with a `bbox`, an `id` and a foreign member the request
/// `@context` names.
fn plot() -> Value {
    json!({
        "type": "Polygon",
        "coordinates": [[[2.3, 48.8], [2.4, 48.8], [2.4, 48.9], [2.3, 48.8]]],
        "bbox": [2.3, 48.8, 2.4, 48.9],
        "id": "urn:ngsi-ld:Geometry:plot",
        "plotName": "north"
    })
}

/// Assert that the `GeoProperty` `value` holds the `bbox`, the `id` and the
/// foreign member of [`plot`], the member expanded to `plot_name`.
fn assert_plot_members(value: &FamilyValue, plot_name: &str) {
    let members = value.geometry().and_then(|geometry| geometry.members()).expect("the members are kept");
    pretty_assertions::assert_eq!(members.id().map(NodeId::as_str), Some("urn:ngsi-ld:Geometry:plot"));
    assert!(members.bbox().is_some(), "{members:?}");
    pretty_assertions::assert_eq!(members.foreign().keys().map(ExpandedValueName::as_str).collect::<Vec<_>>(), vec![plot_name]);
}

/// Clauses 5.6.4.4 and 5.5.12 keep the type of the attribute a fragment
/// naming none updates, and clause 4.7.2 makes its String, bare or as a value
/// object, the geometry it encodes: a Partial Attribute Update and a
/// normalized Merge Entity store it as the object written with the type, its
/// `bbox`, `id` and foreign member named by the request `@context`.
#[tokio::test]
async fn a_fragment_naming_no_type_writes_a_geometry_string_onto_a_held_geo_property_as_its_object() {
    let object = plot();
    let context = naming_context();
    for write in [FragmentWrite::PartialUpdate, FragmentWrite::Merge] {
        for attribute in ["footprint", "location"] {
            let name = expanded(attribute);
            let as_object = written_onto_vehicle(write, &context, attribute, &name, &json!({"type": "GeoProperty", "value": object}))
                .await
                .expect("the object lands");
            assert_plot_members(&as_object, "https://ex.org/plotName");
            for value in [json!(object.to_string()), json!({"@value": object.to_string()})] {
                let as_string = written_onto_vehicle(write, &context, attribute, &name, &json!({"value": value}))
                    .await
                    .expect("the string lands");
                pretty_assertions::assert_eq!(as_string, as_object, "{write:?} {attribute} {value}");
            }
        }
    }
}

/// Clause 5.5.7: an attribute a merge fragment writes under a term redefining
/// `location` is held for the JSON-LD processor, and its instance naming no
/// `type` keeps the `GeoProperty` the target holds, its String the geometry it
/// encodes, named by the request `@context`.
#[tokio::test]
async fn a_held_location_naming_no_type_merges_its_geometry_string_as_its_object() {
    let context = ContextSpec::from_body(
        JsonLiteral::admit(r#"{"plotName": "https://ex.org/plotName", "loc": {"@id": "https://uri.etsi.org/ngsi-ld/location", "@type": "@id"}}"#)
            .expect("the redefining context is JSON"),
    );
    let object = plot();
    let name = properties::LOCATION.as_str();
    let as_object = written_onto_vehicle(FragmentWrite::Merge, &context, "loc", name, &json!({"type": "GeoProperty", "value": object}))
        .await
        .expect("the object lands");
    assert_plot_members(&as_object, "https://ex.org/plotName");
    for fragment in [
        json!({"value": object.to_string()}),
        json!({"type": "GeoProperty", "value": object.to_string()}),
    ] {
        let as_string = written_onto_vehicle(FragmentWrite::Merge, &context, "loc", name, &fragment)
            .await
            .expect("the string lands");
        pretty_assertions::assert_eq!(as_string, as_object, "{fragment}");
    }
}

/// Clause 4.5.2.3: a Property's String is a String whatever its text, so a
/// fragment naming no `type` writes a geometry-shaped String onto a Property
/// as that String.
#[tokio::test]
async fn a_geometry_shaped_string_naming_no_type_stays_the_string_of_a_held_property() {
    let text = plot().to_string();
    let context = naming_context();
    let name = expanded("note");
    for write in [FragmentWrite::PartialUpdate, FragmentWrite::Merge] {
        let as_string = written_onto_vehicle(write, &context, "note", &name, &json!({"value": text}))
            .await
            .expect("the String lands");
        let typed = written_onto_vehicle(write, &context, "note", &name, &json!({"type": "Property", "value": text}))
            .await
            .expect("the String lands");
        pretty_assertions::assert_eq!(as_string, typed, "{write:?}");
        assert!(matches!(as_string, FamilyValue::Property { .. }), "{write:?}: {as_string:?}");
    }
}

/// Clause 4.7.2 accepts the String "if and only if" it encodes a geometry, so
/// a String encoding none, written naming no `type` onto a `GeoProperty`, is
/// refused as `BadRequestData`.
#[tokio::test]
async fn a_string_naming_no_type_that_encodes_no_geometry_is_refused_onto_a_held_geo_property() {
    let context = naming_context();
    let name = expanded("footprint");
    for write in [FragmentWrite::PartialUpdate, FragmentWrite::Merge] {
        let refused = written_onto_vehicle(write, &context, "footprint", &name, &json!({"value": "POINT(1 2)"})).await;
        assert!(
            matches!(
                refused,
                Err(EntityError::Validation(EntityValidationReason::MemberAdaptation(
                    MergeFragmentError::ValueOfAnotherType {
                        existing: AttributeType::GeoProperty,
                        ..
                    }
                )))
            ),
            "{write:?}: {refused:?}"
        );
    }
}

/// Clause 4.6.4 refuses the empty key wherever expansion would drop it, so a
/// String carrying a member named by the empty string, written naming no
/// `type` onto a `GeoProperty`, is refused once it is read as the geometry.
#[tokio::test]
async fn a_string_naming_no_type_whose_geometry_holds_an_empty_key_is_refused_onto_a_held_geo_property() {
    let context = naming_context();
    let name = expanded("footprint");
    let text = json!({"type": "Point", "coordinates": [1, 2], "": 1}).to_string();
    for write in [FragmentWrite::PartialUpdate, FragmentWrite::Merge] {
        let refused = written_onto_vehicle(write, &context, "footprint", &name, &json!({"value": text})).await;
        assert!(
            matches!(
                refused,
                Err(EntityError::Validation(EntityValidationReason::MemberKey(CompactKeyError::EmptyKey { .. })))
            ),
            "{write:?}: {refused:?}"
        );
    }
}

/// Table 6.5.3.4-1 reads a simplified String onto a `GeoProperty` as the
/// geometry it encodes, and clause 4.6.4 then refuses the empty key its
/// geometry holds, as it does where the geometry is written as an object.
#[tokio::test]
async fn a_simplified_merge_of_a_string_geometry_holding_an_empty_key_is_refused() {
    let encoded = json!({"type": "Point", "coordinates": [2.35, 48.85], "": 1}).to_string();
    let refused = simplified_merge_into_located_vehicle(&json!({"location": encoded}), true).await;
    assert!(
        matches!(
            refused,
            Err(EntityError::Validation(EntityValidationReason::MemberKey(CompactKeyError::EmptyKey { .. })))
        ),
        "{refused:?}"
    );
}
