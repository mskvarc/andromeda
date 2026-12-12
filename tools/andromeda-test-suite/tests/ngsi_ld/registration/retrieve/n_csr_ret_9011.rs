//! A registration geometry's foreign member under a set term reads back as the array it was written as.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    core_context::under_inline_context,
    geometry_matcher::geometry,
    geometry_members::foreign_member,
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Create Context Source Registration as application/ld+json under a body @context defining `tags` as a term
/// with an `@set` container, with a `location` Point carrying the foreign member `tags` holding `["a"]`, and Retrieve
/// Context Source Registration answers `location` with `tags` holding `["a"]`
/// Clause: 4.6.4, 4.7.2, 5.2.9, 5.10.1
/// Recorded: IETF RFC 7946 section 6.1 leaves a foreign member's content to the writer, so the member keeps the array
/// it was written with whatever the container of the term its name is
#[gtest]
#[tokio::test]
async fn n_csr_ret_9011_a_registration_geometrys_foreign_member_under_a_set_term_reads_back_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("tags")?;
    let depot_type = namespace.entity_type("Depot")?;
    let location = Geometry::from(Shape::Point(Position::try_new(1.0, 2.0)?)).with_foreign_member("tags".parse()?, r#"["a"]"#.parse::<RawJson>()?);
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type)]).build()?])
        .location(location)
        .build()?;
    let tagging = under_inline_context(&broker, r#"{"tags": {"@id": "https://example.org/tags", "@container": "@set"}}"#)?;
    tagging.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    let location = retrieved.location();
    expect_that!(location, some(geometry().of_type("Point")));
    expect_that!(
        location.and_then(|location| foreign_member(location, "tags")),
        some(eq(&sonic_rs::json!(["a"])))
    );
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
