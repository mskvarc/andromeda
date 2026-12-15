//! A registration geoquery selects a registration whose geometry was written as a JSON string as it selects one
//! written as the object.

use andromeda_test_suite::{
    broker,
    cleanup::{Cleanup, Removal},
    config::SuiteConfig,
    geometry_strings::Written,
    namespace::Namespace,
    rectangle_polygon::rectangle_polygon,
    registration_geometry_strings::{GEOMETRY_MEMBERS, far_geometries, near_geometries, register_with_geometries},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::geoquery,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: five Context Source Registrations of one type, three writing `location`, `observationSpace` and
/// `operationSpace` over the gate area of Berlin as geometry objects, as their clause 4.7.2 strings and as those strings
/// in value objects, and two writing them over Madrid as objects and as strings; Query Context Source Registrations by
/// type with `georel=intersects` over a box around the gate and `geoproperty` naming each member answers the three
/// gate registrations, and over a box around Madrid the two Madrid registrations
/// Clause: 4.7.2, 4.10, 5.2.9, 5.10.2.4
#[gtest]
#[tokio::test]
async fn n_csr_qry_9600_a_registration_geoquery_selects_a_geometry_written_as_a_json_string_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let depot_type = namespace.entity_type("Depot")?;
    let near = near_geometries(&namespace)?;
    let far = far_geometries(&namespace)?;
    let mut cleanup = Cleanup::of(&broker);
    let mut near_ids = Vec::new();
    let mut far_ids = Vec::new();
    for (place, geometries, forms, ids) in [
        ("gate", &near, [Written::Object, Written::Text, Written::ValueObject].as_slice(), &mut near_ids),
        ("madrid", &far, [Written::Object, Written::Text].as_slice(), &mut far_ids),
    ] {
        for written in forms {
            let registration_id = namespace.registration_id(format!("{place}-{written:?}").to_lowercase())?;
            let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type.clone())]).build()?])
                .build()?;
            register_with_geometries(&broker, &registration, geometries, *written).await?;
            cleanup.remove(Removal::Registration(registration_id.clone()));
            ids.push(registration_id.as_str().to_owned());
        }
    }
    near_ids.sort();
    far_ids.sort();
    for member in GEOMETRY_MEMBERS {
        for (area, expected) in [
            (rectangle_polygon(13.2, 52.3, 13.6, 52.7)?, &near_ids),
            (rectangle_polygon(-3.9, 40.2, -3.5, 40.6)?, &far_ids),
        ] {
            let page = broker
                .with_accept(Accept::any())
                .registrations()
                .query()
                .geo_q(geoquery::intersects(area).geoproperty(member))
                .entity_type(&depot_type)
                .send()
                .await?;
            let mut answered = page
                .items()
                .iter()
                .map(|registration| registration.id().as_str().to_owned())
                .collect::<Vec<_>>();
            answered.sort();
            expect_that!(&answered, eq(expected), "{member}");
        }
    }
    Ok(())
}
