//! The `commit-synchronous` mode: every write path updates the index before it
//! returns.

use crate::{
    admission_fixture::{admitted_batch, admitted_context, admitted_entity},
    merge_options::MergeOptions,
    side_effect::SideEffectPlacement,
    spatial_acceleration::SpatialAcceleration,
    spatial_write_visibility::{
        geo_query::{create, first_page, narrowed_ids, narrowed_on, near_origin, near_origin_among, uri, vehicle_at, warm_index},
        write_service::indexed_service,
    },
    write_kind::{BatchCreate, MergeEntity},
    write_target::WriteTarget,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::{
    attribute::merge_member::MergeMember,
    entity::{Entity, EntityPatch},
};
use andromeda_ngsi_ld_query::geo::default_location_narrowing::CandidateExtent;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::sync::Arc;

/// The vehicles `fleet-<from>` to `fleet-<to - 1>`, each 0.00001 degrees of
/// longitude east of the one before, from the origin: the 405th lies 450 m
/// east of it.
fn fleet(from: usize, to: usize) -> Vec<Entity> {
    (from..to)
        .map(|n| {
            let longitude = 0.00001 * f64::from(u32::try_from(n).expect("a small fleet"));
            sonic_rs::from_value(&vehicle_at(&format!("urn:ngsi-ld:Vehicle:fleet-{n}"), longitude)).expect("a valid entity")
        })
        .collect()
}

/// The vehicles `fleet-<from>-far` to `fleet-<to - 1>-far`, 10 degrees east
/// of the origin, each right after its `fleet-<n>` in identifier order.
fn far_fleet(from: usize, to: usize) -> Vec<Entity> {
    (from..to)
        .map(|n| sonic_rs::from_value(&vehicle_at(&format!("urn:ngsi-ld:Vehicle:fleet-{n}-far"), 10.0)).expect("a valid entity"))
        .collect()
}

#[tokio::test]
async fn under_commit_synchronous_a_created_entity_is_a_candidate_for_the_next_geo_query() {
    let index = warm_index();
    let service = indexed_service(&index);
    let query = near_origin("urn:ngsi-ld:Vehicle:new");
    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(Arc::clone(&index)), &query).await,
        Some(Vec::new())
    );

    create(&service, vehicle_at("urn:ngsi-ld:Vehicle:new", 0.001)).await;

    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &query).await,
        Some(vec![uri("urn:ngsi-ld:Vehicle:new")])
    );
}

#[tokio::test]
async fn under_commit_synchronous_a_merge_moving_an_entity_into_range_makes_it_a_candidate() {
    let index = warm_index();
    let service = indexed_service(&index);
    create(&service, vehicle_at("urn:ngsi-ld:Vehicle:mover", 50.0)).await;
    let query = near_origin("urn:ngsi-ld:Vehicle:mover");
    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(Arc::clone(&index)), &query).await,
        Some(Vec::new())
    );

    let patch: EntityPatch<MergeMember> =
        sonic_rs::from_value(&json!({"location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [0.002, 0.0]}}})).expect("a valid patch");
    let admitted = admitted_entity::<MergeEntity>(&service, &patch, &ContextSpec::core_only()).await;
    service
        .merge(
            &ContextTarget::Live,
            WriteTarget::new(&uri("urn:ngsi-ld:Vehicle:mover"), None),
            &patch,
            admitted,
            &admitted_context(&service, &ContextSpec::core_only()).await,
            MergeOptions::default(),
        )
        .await
        .expect("the merge lands");

    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &query).await,
        Some(vec![uri("urn:ngsi-ld:Vehicle:mover")])
    );
}

#[tokio::test]
async fn under_commit_synchronous_a_deleted_entity_leaves_the_candidates() {
    let index = warm_index();
    let service = indexed_service(&index);
    create(&service, vehicle_at("urn:ngsi-ld:Vehicle:gone", 0.001)).await;
    service
        .delete(&ContextTarget::Live, WriteTarget::new(&uri("urn:ngsi-ld:Vehicle:gone"), None))
        .await
        .expect("the delete lands");

    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &near_origin("urn:ngsi-ld:Vehicle:gone")).await,
        Some(Vec::new())
    );
}

/// The batch's in-process events are deferred to the side-effect worker, which
/// may run long after the response; the index is not among the things it
/// defers.
#[tokio::test]
async fn under_commit_synchronous_an_enqueued_batch_create_is_a_candidate_before_its_side_effects_run() {
    let index = warm_index();
    let service = indexed_service(&index);
    let entity: Entity = sonic_rs::from_value(&vehicle_at("urn:ngsi-ld:Vehicle:batched", 0.001)).expect("a valid entity");
    let admitted = admitted_batch(&service, BatchCreate, vec![entity], &ContextSpec::core_only()).await;
    service
        .batch_create(SideEffectPlacement::DeferredOnLive, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the batch create lands");

    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &near_origin("urn:ngsi-ld:Vehicle:batched")).await,
        Some(vec![uri("urn:ngsi-ld:Vehicle:batched")])
    );
}

/// A page of 100 read with the row past it needs 101 matches, and the index
/// names four candidates for each: the first 404 in identifier order, and
/// whether more follow. A far vehicle after each keeps one in two of the
/// entries the index walks a candidate, so it narrows rather than leave
/// dense candidates to the store.
#[tokio::test]
async fn under_commit_synchronous_a_page_of_100_is_narrowed_to_its_first_404_candidates() {
    let index = warm_index();
    let service = indexed_service(&index);
    let every_vehicle = near_origin_among(Vec::new());
    let admitted = admitted_batch(
        &service,
        BatchCreate,
        fleet(0, 404).into_iter().chain(far_fleet(0, 405)).collect(),
        &ContextSpec::core_only(),
    )
    .await;
    service
        .batch_create(SideEffectPlacement::DeferredOnLive, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the batch create lands");
    let (every, extent) = narrowed_on(SpatialAcceleration::CommitSynchronous(Arc::clone(&index)), &every_vehicle, &first_page())
        .await
        .expect("the index narrows the page");
    assert_eq!((every.len(), extent), (404, CandidateExtent::Complete));

    let admitted = admitted_batch(&service, BatchCreate, fleet(404, 405), &ContextSpec::core_only()).await;
    service
        .batch_create(SideEffectPlacement::DeferredOnLive, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the batch create lands");
    let (first, extent) = narrowed_on(SpatialAcceleration::CommitSynchronous(index), &every_vehicle, &first_page())
        .await
        .expect("the index narrows the page");
    assert_eq!((first.len(), extent), (404, CandidateExtent::Prefix));
    assert!(
        first.is_sorted_by(|left, right| left.as_str() < right.as_str()),
        "the candidates run in identifier order"
    );
}

/// A request naming its entities is answered by no other, so the index names
/// the named ones however many others meet the geo-query.
#[tokio::test]
async fn under_commit_synchronous_a_geo_query_naming_its_entities_names_only_them() {
    let index = warm_index();
    let service = indexed_service(&index);
    let admitted = admitted_batch(&service, BatchCreate, fleet(0, 65), &ContextSpec::core_only()).await;
    service
        .batch_create(SideEffectPlacement::DeferredOnLive, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the batch create lands");
    let named = vec![uri("urn:ngsi-ld:Vehicle:fleet-0"), uri("urn:ngsi-ld:Vehicle:fleet-64")];
    let narrowed = narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &near_origin_among(named.clone()))
        .await
        .expect("the named vehicles narrow the query");
    assert_eq!(narrowed, named);
}

/// Clause 5.7.2.4: any `location` instance meeting the restriction is enough.
/// The index holds the default instance alone, which here lies far outside the
/// area, so it finds no candidate, and that narrows the default instance
/// only: the request's identifiers and the geo-query reach the store intact,
/// and the store evaluates the `datasetId` instance that does lie inside.
#[tokio::test]
async fn under_commit_synchronous_an_entity_matching_only_through_a_dataset_instance_is_not_narrowed_away() {
    let index = warm_index();
    let service = indexed_service(&index);
    create(
        &service,
        json!({
            "id": "urn:ngsi-ld:Vehicle:two-fixes",
            "type": "Vehicle",
            "location": [
                {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [50.0, 0.0]}},
                {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [0.001, 0.0]}, "datasetId": "urn:ngsi-ld:Dataset:gps"}
            ]
        }),
    )
    .await;

    assert_eq!(
        narrowed_ids(SpatialAcceleration::CommitSynchronous(index), &near_origin("urn:ngsi-ld:Vehicle:two-fixes")).await,
        Some(Vec::new()),
        "the default instance is outside; the dataset instance is left to the store"
    );
}
