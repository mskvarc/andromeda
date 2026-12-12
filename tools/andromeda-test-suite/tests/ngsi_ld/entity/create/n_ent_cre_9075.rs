//! A geometry id that is no string, or that is the NGSI-LD Null, is bad request data.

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

/// Pins: Create Entity with the `GeoProperty` location holding a Point whose member `id` is the number 7 answers 400
/// `BadRequestData`, and with a Point whose `id` is "urn:ngsi-ld:null" answers 400 `BadRequestData`; neither Entity is
/// created
/// Clause: 4.4, 4.5.0, 4.7.1
/// Recorded: the core @context maps a geometry's `id` to `@id`, which JSON-LD 1.1 expansion refuses when it is no
/// string; a geometry is replaced whole, so the NGSI-LD Null beside its positions deletes nothing and is no value
#[gtest]
#[tokio::test]
async fn n_ent_cre_9075_a_geometry_id_that_is_no_string_or_the_null_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let parcel_type = namespace.entity_type("Parcel")?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for (suffix, id) in [("number", "7"), ("null", r#""urn:ngsi-ld:null""#)] {
        let parcel_id = namespace.urn("Parcel", suffix)?;
        let point = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?)).with_foreign_member("id".parse()?, id.parse::<RawJson>()?);
        let parcel = Entity::builder()
            .id(parcel_id.clone())
            .entity_type(parcel_type.clone())
            .geo_property("location", point)
            .build()?;
        let answer = broker.with_responses().entities().create(&parcel).send().await;
        expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{suffix}");
        let retrieved = json.entities().retrieve(&parcel_id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{suffix}");
    }
    Ok(())
}
