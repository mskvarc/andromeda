//! A key of a value or a geometry foreign member the request's @context maps to null is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{
        Context,
        ContextEntry,
        Entity,
        ErrorType,
        InlineContext,
        NgsiLdMediaType,
        RawJson,
        Value,
        geometry::{Geometry, Position, Shape},
    },
};

/// Pins: Create Entity under a body @context defining the term dropped as null, or with a null `@id`, answers 400
/// `BadRequestData` naming /p/value/dropped for the Property p whose value is `{"dropped": 1, "name": "y"}`, and
/// naming /location/value/dropped for the `GeoProperty` location holding a Point whose foreign member dropped is 1;
/// no Entity is created
/// Clause: 4.6.4, 4.7.2, 5.5.4, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
/// Recorded: 4.6.4 asks for a value back as written; a term whose IRI mapping is null expands to nothing, and
/// expansion drops a key written with it together with the value under it; Andromeda refuses the key with
/// `BadRequestData` naming where it stands rather than store the entity without it
#[gtest]
#[tokio::test]
async fn o_ctx_exp_9800_a_key_the_context_maps_to_null_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    let shop_type = namespace.entity_type("Shop")?;
    for (form, context) in [("null", r#"{"dropped": null}"#), ("null-id", r#"{"dropped": {"@id": null}}"#)] {
        let writer = broker
            .with_context(Context::Single(ContextEntry::Inline(context.parse::<InlineContext>()?)))?
            .with_context_delivery(ContextDelivery::LdJsonBody);
        let in_value_id = namespace.urn("Shop", format!("{form}-in-value"))?;
        let in_value = Entity::builder()
            .id(in_value_id.clone())
            .entity_type(shop_type.clone())
            .property("p", object([("dropped", Value::from(1)), ("name", Value::from("y"))]))
            .build()?;
        let answer = writer.with_responses().entities().create(&in_value).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/dropped"),
            "{form}"
        );
        let in_geometry_id = namespace.urn("Shop", format!("{form}-in-geometry"))?;
        let point = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?)).with_foreign_member("dropped".parse()?, "1".parse::<RawJson>()?);
        let in_geometry = Entity::builder()
            .id(in_geometry_id.clone())
            .entity_type(shop_type.clone())
            .geo_property("location", point)
            .build()?;
        let answer_2 = writer.with_responses().entities().create(&in_geometry).send().await;
        expect_that!(
            &answer_2,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/location/value/dropped"),
            "{form}"
        );
        for id in [&in_value_id, &in_geometry_id] {
            let retrieved = json.entities().retrieve(id).send().await;
            expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{form} {id}");
        }
    }
    Ok(())
}
