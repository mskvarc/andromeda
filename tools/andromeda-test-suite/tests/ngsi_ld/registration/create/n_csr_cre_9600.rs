//! A registration geometry written as a JSON string is answered as the geometry object it encodes.

use andromeda_test_suite::{
    broker,
    cleanup::{Cleanup, Removal},
    config::SuiteConfig,
    core_context::under_inline_context,
    geometry_strings::Written,
    namespace::Namespace,
    registration_geometry_strings::{geometries_of, near_geometries, register_with_geometries, registration_with_id, retrieved_registration},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};
use sonic_rs::Value;

/// Pins: Create Context Source Registration writing `location` as a Polygon carrying a `bbox`, foreign members and an
/// `id`, `observationSpace` as a Point carrying a `bbox` and a foreign member and `operationSpace` as a `LineString`
/// carrying an `id`, each as the geometry object, as its clause 4.7.2 string and as that string in a value object,
/// under the core `@context` and under one setting the default `@language` `fr`, answers 201 every time; Retrieve
/// Context Source Registration and Query Context Source Registrations by type answer each of the three members of
/// every such registration as the geometry object written, members and `id` included
/// Clause: 4.7.1, 4.7.2, 5.2.9, 5.9.2, 5.10.1, 5.10.2, JSON-LD 1.1 section 9.5
#[gtest]
#[tokio::test]
async fn n_csr_cre_9600_a_registration_geometry_written_as_a_json_string_is_answered_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let geometries = near_geometries(&namespace)?;
    let mut cleanup = Cleanup::of(&broker);
    for (label, writer) in [("Core", broker::front()?), ("French", under_inline_context(&broker, r#"{"@language": "fr"}"#)?)] {
        let depot_type = namespace.entity_type(&format!("Depot{label}"))?;
        let mut written_ids = Vec::new();
        for written in [Written::Object, Written::Text, Written::ValueObject] {
            let registration_id = namespace.registration_id(format!("{label}-{written:?}").to_lowercase())?;
            let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type.clone())]).build()?])
                .build()?;
            register_with_geometries(&writer, &registration, &geometries, written).await?;
            cleanup.remove(Removal::Registration(registration_id.clone()));
            written_ids.push((written, registration_id));
        }
        let received = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .query()
            .entity_type(&depot_type)
            .send()
            .await?;
        let queried: Value = sonic_rs::from_slice(&received.body)?;
        for (written, registration_id) in &written_ids {
            let retrieved = retrieved_registration(&broker, registration_id).await?;
            expect_that!(&geometries_of(&retrieved), eq(&geometries), "retrieved, {label}, {written:?}");
            expect_that!(
                registration_with_id(&queried, registration_id).map(geometries_of).as_ref(),
                some(eq(&geometries)),
                "queried, {label}, {written:?}"
            );
        }
    }
    Ok(())
}
