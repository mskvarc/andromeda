//! A ring closing a millionth of a degree from its opening is refused and not created.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};

/// Pins: Create Entity with a `location` Polygon whose ring opens on `[0,0]` and closes on `[0.000001,0]` answers 400
/// `BadRequestData` naming `location`, and Retrieve Entity answers 404
/// Clause: 4.7.1, 4.7.2, 5.5.4, 5.6.1.4
/// Recorded: IETF RFC 7946 section 3.1.6 requires the first and last positions of a linear ring to contain identical
/// values, and `0.000001` is not `0`
#[gtest]
#[tokio::test]
async fn n_ent_cre_9080_a_ring_closing_a_millionth_of_a_degree_from_its_opening_is_refused_and_not_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ring_probe_id = namespace.urn("RingProbe", "near-miss")?;
    let ring_probe = Entity::builder()
        .id(ring_probe_id.clone())
        .entity_type(namespace.entity_type("RingProbe")?)
        .build()?;
    // The model refuses it (invalid geometry at location), so `location` is written as text.
    let location: RawJson =
        r#"{"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0.000001, 0]]]}}"#.parse()?;
    let document = UncheckedDocument::from_entity(&ring_probe, Lossless::Normalized).set_member("location", &location);
    let request = broker.unchecked(&CreateEntity::builder().entity(&ring_probe).build())?.document(&document);
    let answer = broker.send_unchecked(request).await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("location")
    );
    let answer_2 = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ring_probe_id)
        .send()
        .await;
    expect_that!(&answer_2, answered(StatusCode::NOT_FOUND));
    Ok(())
}
