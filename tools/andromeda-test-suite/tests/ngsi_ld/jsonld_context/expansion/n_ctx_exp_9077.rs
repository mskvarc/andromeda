//! Every write operation refuses an object list entry written as a node reference.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker::{self, BrokerClient},
    entity_matcher::has_attribute,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    partial_outcome::reported,
    problem::{answered, problem},
    report_matcher::batch_error,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        BatchOperationResult,
        UncheckedDocument,
        UncheckedRequest,
        headers::Accept,
        operation::{BatchCreate, BatchMerge, BatchUpdate, BatchUpsert},
    },
    model::{AttributeKind, Entity, EntityFragment, EntityId, ErrorType, ListRelationship, Lossless, NgsiLdMediaType, RawJson},
};

/// What an entry written as a node reference is refused for, as the refusal of the attribute's `objectList` words it.
const ENTRY_REFUSAL: &str = "an objectList entry written as an object holds the single member 'object', and this one is a node reference under 'id'";

/// The two spellings of the node reference a Core @context request can write.
const SPELLINGS: [&str; 2] = ["@id", "id"];

/// Where a write locates its refusal of the entry.
#[derive(Clone, Copy, Debug)]
enum RefusedAt {
    /// In the request body, which does not decode, at this path of it.
    Body(&'static str),
    /// In the Attribute Fragment, which is read under the attribute its request path names, at this path of the
    /// fragment.
    Fragment(&'static str),
}

impl RefusedAt {
    /// The `detail` of the refusal.
    fn detail(self) -> String {
        match self {
            RefusedAt::Body(path) => format!("the request body does not decode: {}", refused_member(path)),
            RefusedAt::Fragment(path) => refused_member(path),
        }
    }
}

/// The refusal of the `objectList` at `path`, as the decoding of the member words it.
fn refused_member(path: &str) -> String {
    format!("the value at {path} is refused: invalid 'objectList' member: {ENTRY_REFUSAL}")
}

/// The operations that carry a `ListRelationship`: the name, method, path, body and where the refusal stands, with
/// `{{id}}`, `{{type}}`, `{{route}}` and `{{instance}}` filled in.
const WRITES: [(&str, Method, &str, &str, RefusedAt); 8] = [
    (
        "Replace Entity",
        Method::PUT,
        "entities/{{id}}",
        r#"{"type": "{{type}}", "route": {{route}}}"#,
        RefusedAt::Body("/route/objectList"),
    ),
    (
        "Update Attributes",
        Method::PATCH,
        "entities/{{id}}/attrs",
        r#"{"route": {{route}}}"#,
        RefusedAt::Body("/route/objectList"),
    ),
    (
        "Append Attributes",
        Method::POST,
        "entities/{{id}}/attrs",
        r#"{"route": {{route}}}"#,
        RefusedAt::Body("/route/objectList"),
    ),
    (
        "Partial Attribute Update",
        Method::PATCH,
        "entities/{{id}}/attrs/route",
        "{{route}}",
        RefusedAt::Fragment("/objectList"),
    ),
    (
        "Replace Attribute",
        Method::PUT,
        "entities/{{id}}/attrs/route",
        "{{route}}",
        RefusedAt::Fragment("/objectList"),
    ),
    (
        "Merge Entity",
        Method::PATCH,
        "entities/{{id}}",
        r#"{"route": {{route}}}"#,
        RefusedAt::Body("/route/objectList"),
    ),
    (
        "Create or Update Temporal Evolution",
        Method::POST,
        "temporal/entities",
        r#"{"id": "{{id}}", "type": "{{type}}", "route": [{{instance}}]}"#,
        RefusedAt::Body("/route/0/objectList"),
    ),
    (
        "Add Attributes to Temporal Evolution",
        Method::POST,
        "temporal/entities/{{id}}/attrs",
        r#"{"route": [{{instance}}]}"#,
        RefusedAt::Body("/route/0/objectList"),
    ),
];

/// A normalized `ListRelationship` whose one entry is `{"<member>": "<target>"}`.
fn route(member: &str, target: &EntityId) -> String {
    format!(r#"{{"type": "ListRelationship", "objectList": [{{"{member}": "{target}"}}]}}"#)
}

/// The same `ListRelationship` as one temporal instance.
fn instance(member: &str, target: &EntityId) -> String {
    format!(r#"{{"type": "ListRelationship", "objectList": [{{"{member}": "{target}"}}], "observedAt": "2024-01-01T00:00:00Z"}}"#)
}

/// Creates the Vehicle `name` whose `route` names `city`, and answers its id.
async fn seeded(broker: &BrokerClient, namespace: &Namespace, name: &str, city: &EntityId) -> Result<EntityId> {
    let id = namespace.urn("Vehicle", name)?;
    let vehicle = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .list_relationship("route", ListRelationship::builder(vec![city.clone()]))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    Ok(id)
}

/// Checks that Retrieve Entity answers `route` of `id` as the one target `city`.
async fn expect_route(broker: &BrokerClient, id: &EntityId, city: &EntityId, operation: &str) -> Result<()> {
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(id).send().await?;
    expect_that!(
        retrieved.body(),
        has_attribute(
            "route",
            attribute_of(AttributeKind::ListRelationship).list_length(1).list_object(0, city.clone())
        ),
        "{operation}"
    );
    Ok(())
}

/// Checks that a batch answered 207 with `valid` as its one success and `refused` as its one error.
async fn expect_item_refused(broker: &BrokerClient, request: UncheckedRequest, valid: &EntityId, refused: &EntityId, operation: &str) -> Result<()> {
    let report: BatchOperationResult = reported(broker.send_unchecked(request).await)?;
    expect_that!(&report.success, len(eq(1)), "{operation}");
    expect_that!(&report.success, nth(0, eq(valid)), "{operation}");
    expect_that!(&report.errors, len(eq(1)), "{operation}");
    expect_that!(
        &report.errors,
        nth(
            0,
            batch_error()
                .entity(refused)
                .problem(ErrorType::BadRequestData)
                .with_detail(&RefusedAt::Body("/route/objectList").detail())
        ),
        "{operation}"
    );
    Ok(())
}

/// Pins: Replace Entity, Update Attributes, Append Attributes, Partial Attribute Update, Replace Attribute, Merge
/// Entity, Create or Update Temporal Evolution and Add Attributes to Temporal Evolution, each carrying an
/// `objectList` entry written `{"@id": ...}` or `{"id": ...}` under the Core @context, answer 400 `BadRequestData`
/// naming the member `id` and leave `route` as it was, and Batch Entity Creation, Upsert, Update and Merge with one
/// valid item and one such item answer 207, the valid item under `success` and the other under `errors` as
/// `BadRequestData`
/// Clause: 4.5.22.2, 4.5.22.3, 5.5.4, 5.6.2, 5.6.3, 5.6.4, 5.6.7, 5.6.8, 5.6.9, 5.6.11, 5.6.12, 5.6.17, 5.6.18, 5.6.19, 5.6.20
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9077_every_write_operation_refuses_an_object_list_entry_written_as_a_node_reference() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let first = namespace.urn("City", 1)?;
    let second = namespace.urn("City", 2)?;
    for (name, method, path, body, refused_at) in WRITES {
        let id = seeded(&broker, &namespace, &name.replace(' ', "-"), &first).await?;
        for member in SPELLINGS {
            let fill = |text: &str| {
                text.replace("{{id}}", &id.to_string())
                    .replace("{{type}}", vehicle_type.as_ref())
                    .replace("{{route}}", &route(member, &second))
                    .replace("{{instance}}", &instance(member, &second))
            };
            // An entry written as a node reference is no entry the model writes, so each write is sent as written.
            let request = json_request_to(&broker, method.clone(), &fill(path), &fill(body))?;
            expect_that!(
                &broker.send_unchecked(request).await,
                problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(&refused_at.detail()),
                "{name} {member}"
            );
            expect_route(&broker, &id, &first, name).await?;
        }
    }
    for member in SPELLINGS {
        let suffix = member.replace('@', "at-");
        let valid_id = namespace.urn("Vehicle", format!("batch-create-valid-{suffix}"))?;
        let refused_id = namespace.urn("Vehicle", format!("batch-create-refused-{suffix}"))?;
        let entities = [
            Entity::builder().id(valid_id.clone()).entity_type(vehicle_type.clone()).build()?,
            Entity::builder().id(refused_id.clone()).entity_type(vehicle_type.clone()).build()?,
        ];
        let valid_route: RawJson = route("object", &second).parse()?;
        let refused_route: RawJson = route(member, &second).parse()?;
        let documents = [
            UncheckedDocument::from_entity(&entities[0], Lossless::Normalized).set_member("route", &valid_route),
            UncheckedDocument::from_entity(&entities[1], Lossless::Normalized).set_member("route", &refused_route),
        ];
        let request = broker.unchecked(&BatchCreate::builder().entities(&entities).build())?.documents(&documents);
        expect_item_refused(&broker, request, &valid_id, &refused_id, "Batch Entity Creation").await?;
        expect_route(&broker, &valid_id, &second, "Batch Entity Creation").await?;
        let missing = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&refused_id)
            .send()
            .await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "Batch Entity Creation");

        let valid_id = namespace.urn("Vehicle", format!("batch-upsert-valid-{suffix}"))?;
        let refused_id = namespace.urn("Vehicle", format!("batch-upsert-refused-{suffix}"))?;
        let entities = [
            Entity::builder().id(valid_id.clone()).entity_type(vehicle_type.clone()).build()?,
            Entity::builder().id(refused_id.clone()).entity_type(vehicle_type.clone()).build()?,
        ];
        let documents = [
            UncheckedDocument::from_entity(&entities[0], Lossless::Normalized).set_member("route", &valid_route),
            UncheckedDocument::from_entity(&entities[1], Lossless::Normalized).set_member("route", &refused_route),
        ];
        let request = broker.unchecked(&BatchUpsert::builder().entities(&entities).build())?.documents(&documents);
        expect_item_refused(&broker, request, &valid_id, &refused_id, "Batch Entity Upsert").await?;
        expect_route(&broker, &valid_id, &second, "Batch Entity Upsert").await?;
        let missing = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&refused_id)
            .send()
            .await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "Batch Entity Upsert");

        let valid_id = seeded(&broker, &namespace, &format!("batch-update-valid-{suffix}"), &first).await?;
        let refused_id = seeded(&broker, &namespace, &format!("batch-update-refused-{suffix}"), &first).await?;
        let fragments = [
            EntityFragment::for_entity(valid_id.clone(), vehicle_type.clone()).build()?,
            EntityFragment::for_entity(refused_id.clone(), vehicle_type.clone()).build()?,
        ];
        let documents = [
            UncheckedDocument::try_from(fragments[0].render(Lossless::Normalized))?.set_member("route", &valid_route),
            UncheckedDocument::try_from(fragments[1].render(Lossless::Normalized))?.set_member("route", &refused_route),
        ];
        let request = broker.unchecked(&BatchUpdate::builder().fragments(&fragments).build())?.documents(&documents);
        expect_item_refused(&broker, request, &valid_id, &refused_id, "Batch Entity Update").await?;
        expect_route(&broker, &valid_id, &second, "Batch Entity Update").await?;
        expect_route(&broker, &refused_id, &first, "Batch Entity Update").await?;

        let valid_id = seeded(&broker, &namespace, &format!("batch-merge-valid-{suffix}"), &first).await?;
        let refused_id = seeded(&broker, &namespace, &format!("batch-merge-refused-{suffix}"), &first).await?;
        let fragments = [
            EntityFragment::for_entity(valid_id.clone(), vehicle_type.clone()).build()?,
            EntityFragment::for_entity(refused_id.clone(), vehicle_type.clone()).build()?,
        ];
        let documents = [
            UncheckedDocument::try_from(fragments[0].render(Lossless::Normalized))?.set_member("route", &valid_route),
            UncheckedDocument::try_from(fragments[1].render(Lossless::Normalized))?.set_member("route", &refused_route),
        ];
        let request = broker.unchecked(&BatchMerge::builder().fragments(&fragments).build())?.documents(&documents);
        expect_item_refused(&broker, request, &valid_id, &refused_id, "Batch Entity Merge").await?;
        expect_route(&broker, &valid_id, &second, "Batch Entity Merge").await?;
        expect_route(&broker, &refused_id, &first, "Batch Entity Merge").await?;
    }
    Ok(())
}
