//! An update replacing a registration geometry by one written as a JSON string, or the reverse, answers the new
//! geometry as an object.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    geometry_strings::Written,
    namespace::Namespace,
    registration_geometry_strings::{far_geometries, geometries_of, near_geometries, register_with_geometries, retrieved_registration, update_geometries},
};
use googletest::prelude::*;
use ngsi_ld::registration::{CSourceRegistration, EntityInfo, RegistrationInfo};

/// Pins: a Context Source Registration created with `location`, `observationSpace` and `operationSpace` written as
/// geometry objects carrying a `bbox`, foreign members or an `id`; Update Context Source Registration replacing all
/// three by other geometries written as their clause 4.7.2 strings, then by the first geometries written as objects,
/// then by the others written as their strings in value objects, answers 204 each time, and Retrieve Context Source
/// Registration answers after each update the geometries that update wrote, each as the geometry object, members and
/// `id` included
/// Clause: 4.7.2, 5.2.9, 5.5.8, 5.9.3, 5.10.1
#[gtest]
#[tokio::test]
async fn n_csr_upd_9600_an_update_between_a_geometry_and_its_json_string_answers_the_new_geometry_as_an_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id("moved")?;
    let depot_type = namespace.entity_type("Depot")?;
    let near = near_geometries(&namespace)?;
    let far = far_geometries(&namespace)?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type)]).build()?])
        .build()?;
    register_with_geometries(&broker, &registration, &near, Written::Object).await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    expect_that!(&geometries_of(&retrieved_registration(&broker, &registration_id).await?), eq(&near), "created");
    for (geometries, written) in [(&far, Written::Text), (&near, Written::Object), (&far, Written::ValueObject)] {
        update_geometries(&broker, &registration_id, geometries, written).await?;
        expect_that!(
            &geometries_of(&retrieved_registration(&broker, &registration_id).await?),
            eq(geometries),
            "updated, {written:?}"
        );
    }
    broker.registrations().delete(&registration_id).send().await?;
    Ok(())
}
