//! A geometry written with `@id` or an alias of `@id` reads back with `id` alone.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker,
    core_context::under_inline_context,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
};

/// Pins: Create Entity whose `GeoProperty` location is the Point 1.5, 2.5 written with the member `@id` holding a
/// Geometry URN, and Create Entity as application/ld+json under a body @context aliasing `gid` to `@id` whose location
/// is that Point written with `gid` holding a Geometry URN, each answer 201, and Retrieve Entity answers each location
/// as the Point with `id` holding its URN and neither `@id` nor `gid`
/// Clause: 4.4, 4.6.4, 4.7.1, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ent_cre_9074_a_geometry_written_with_the_keyword_or_an_alias_of_id_reads_back_with_id_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let depot_type = namespace.entity_type("Depot")?;
    let aliasing = under_inline_context(&broker, r#"{"gid": "@id"}"#)?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for (suffix, key, writer) in [("keyword", "@id", &broker), ("alias", "gid", &aliasing)] {
        let depot_id = namespace.urn("Depot", suffix)?;
        let geometry_id = sonic_rs::to_string(namespace.urn("Geometry", suffix)?.as_str())?.parse::<RawJson>()?;
        let point = || -> Result<Geometry> { Ok(Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?))) };
        let depot = Entity::builder()
            .id(depot_id.clone())
            .entity_type(depot_type.clone())
            .geo_property("location", point()?.with_foreign_member(key.parse()?, geometry_id.clone()))
            .build()?;
        writer.entities().create(&depot).send().await?.done()?;
        let retrieved = json.entities().retrieve(&depot_id).send().await?;
        expect_that!(
            retrieved.body(),
            has_attribute("location", geo_property().geometry(point()?.with_foreign_member("id".parse()?, geometry_id))),
            "{suffix}"
        );
    }
    Ok(())
}
