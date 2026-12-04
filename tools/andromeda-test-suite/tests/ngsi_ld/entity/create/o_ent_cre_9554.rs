//! A geometry foreign member holding a key spelled `@none`, or named by the empty string, is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        ErrorType,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
};

/// Pins: Create Entity with the `GeoProperty` location holding a Point whose foreign member props is `{"@none": 1}`
/// answers 400 `BadRequestData` naming /location/value/props/@none, and with a Point whose foreign member is named by
/// the empty string answers 400 `BadRequestData` naming /location/value/; neither Entity is created
/// Clause: 4.6.4, 4.7.2, 5.5.4
/// Recorded: 4.6.4 asks for a value back as written; JSON-LD 1.1 expansion drops `@none` from a node object, and
/// expands the empty key to the `@vocab` IRI, which compaction cannot return as the empty key; Andromeda refuses both
/// in a geometry's foreign members, as in any value, with `BadRequestData` naming where they stand
#[gtest]
#[tokio::test]
async fn o_ent_cre_9554_a_foreign_member_holding_none_or_named_empty_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let parcel_type = namespace.entity_type("Parcel")?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for (suffix, name, member, path) in [
        ("none-key", "props", r#"{"@none": 1}"#, "/location/value/props/@none"),
        ("empty-name", "", "1", "/location/value/"),
    ] {
        let parcel_id = namespace.urn("Parcel", suffix)?;
        let point = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?)).with_foreign_member(name.parse()?, member.parse::<RawJson>()?);
        let parcel = Entity::builder()
            .id(parcel_id.clone())
            .entity_type(parcel_type.clone())
            .geo_property("location", point)
            .build()?;
        let answer = broker.with_responses().entities().create(&parcel).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing(path),
            "{suffix}"
        );
        let retrieved = json.entities().retrieve(&parcel_id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{suffix}");
    }
    Ok(())
}
