//! A registration geometry written as a JSON string that encodes no admitted geometry is bad request data.

use andromeda_test_suite::{
    broker,
    config::SuiteConfig,
    geometry_strings::Written,
    namespace::Namespace,
    problem::problem,
    registration_geometry_strings::GEOMETRY_MEMBERS,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};
use sonic_rs::json;

/// Pins: Create Context Source Registration writing `location`, `observationSpace` or `operationSpace` as a JSON
/// string, bare or in a value object, that is no JSON text, or that encodes an array, a `GeometryCollection`, a Point
/// at latitude 91, a Point holding the JSON-LD keyword `@language` or a Point whose `bbox` holds three numbers, answers
/// 400 `BadRequestData` and creates no registration, as the member written as the JSON the string encodes does
/// Clause: 4.7.1, 4.7.2, 5.2.9, 5.9.2
/// Recorded: a geometry holds no JSON-LD keyword but the `type` and `id` spellings clause 4.4 admits, and IETF RFC 7946
/// section 5 gives a `bbox` two numbers per dimension
#[gtest]
#[tokio::test]
async fn n_csr_cre_9601_a_registration_geometry_string_encoding_no_admitted_geometry_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let depot_type = namespace.entity_type("Depot")?;
    let not_json = "POINT(13.4 52.5)";
    let refused = [
        ("array", json!([13.4, 52.5])),
        (
            "collection",
            json!({"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [13.4, 52.5]}]}),
        ),
        ("latitude", json!({"type": "Point", "coordinates": [13.4, 91.0]})),
        ("keyword", json!({"type": "Point", "coordinates": [13.4, 52.5], "@language": "fr"})),
        ("bbox", json!({"type": "Point", "coordinates": [13.4, 52.5], "bbox": [13.4, 52.5, 13.4]})),
    ];
    let cases: Vec<(&str, Written, sonic_rs::Value)> = [
        ("text", Written::Text, json!(not_json)),
        ("text", Written::ValueObject, json!({"@value": not_json})),
    ]
    .into_iter()
    .chain(
        refused
            .iter()
            .flat_map(|(label, geometry)| [Written::Object, Written::Text, Written::ValueObject].map(|written| (*label, written, written.value(geometry)))),
    )
    .collect();
    for member in GEOMETRY_MEMBERS {
        for (label, written, value) in &cases {
            let registration_id = namespace.registration_id(format!("{member}-{label}-{written:?}").to_lowercase())?;
            let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type.clone())]).build()?])
                .build()?;
            let document = UncheckedDocument::try_from(registration.render())?.set_member(member, &value.to_string().parse::<RawJson>()?);
            let request = broker
                .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
                .document(&document);
            expect_that!(
                &broker.send_unchecked(request).await,
                problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
                "{member}, {label}, {written:?}"
            );
            let absent = broker
                .with_responses()
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .registrations()
                .retrieve(&registration_id)
                .send()
                .await;
            expect_that!(
                &absent,
                problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound),
                "{member}, {label}, {written:?}"
            );
        }
    }
    Ok(())
}
