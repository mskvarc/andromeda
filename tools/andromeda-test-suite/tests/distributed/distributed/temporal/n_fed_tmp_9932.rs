//! A source history with an instance of more values than one may hold is left out with warning 111.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    evolution_matcher::{has_evolution, lacks_evolution},
    many_entries::ManyEntries,
    namespace::Namespace,
    outcome::Upserted,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, StatusCode};
use ngsi_ld::{
    http::headers::{Accept, NgsiLdWarning, WarningCode},
    model::{Property, evolution::TemporalEntity},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// The numbers one instance of the first answer holds: more than the 1 000 000 values an Entity may hold by default.
const PAST: usize = 3_900_000;

/// The numbers each of the three instances of the second answer holds: together more than an Entity may hold.
const WITHIN: usize = 400_000;

/// Pins: Retrieve Temporal Evolution of an Entity with local history whose inclusive source answers one speed instance
/// of 3 900 000 numbers answers 200 with the local history only and NGSILD-Warning code 111. Where the source answers
/// three instances of 400 000 numbers each, the answer holds them and no warning
/// Clause: 5.7.3.4, 6.3.17
/// Recorded: a history grows with every instance recorded, so the limit on the values of an Entity holds for each
/// instance of it
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9932_a_source_history_with_an_instance_past_the_value_limit_is_left_out_with_warning_111() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let registration_id = namespace.registration_id(1)?;
    let evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("fuelLevel", Property::builder(70).observed_at("2024-01-01T00:00:00Z".parse()?))
        .build()?;
    broker
        .temporal()
        .create_or_update(&evolution)
        .locality(Locality::Local)
        .send()
        .await?
        .created()?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id(vehicle_id.clone())])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let instance = |day: usize, count: usize| -> Result<String> {
        let numbers = ManyEntries::Numbers.attribute(count).or_fail()?;
        let open = numbers.strip_suffix('}').or_fail()?;
        Ok(format!(r#"{open},"observedAt":"2024-01-0{day}T00:00:00Z"}}"#))
    };
    let answered_with = |instances: &str| format!(r#"{{"id":"{vehicle_id}","type":"{vehicle_type}","speed":[{instances}]}}"#);
    let within = [instance(1, WITHIN)?, instance(2, WITHIN)?, instance(3, WITHIN)?].join(",");
    let answers = [answered_with(&instance(1, PAST)?), answered_with(&within)]
        .map(|history| source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &history));
    let source_path = format!("/a/ngsi-ld/v1/temporal/entities/{vehicle_id}");
    source
        .answer_in_turn(|| Mock::given(method("GET")).and(path(source_path.as_str())), Vec::from(answers))
        .await?;
    for is_read in [false, true] {
        let retrieved = broker.with_accept(Accept::any()).temporal().retrieve(&vehicle_id).send().await?;
        let history = retrieved.body();
        expect_that!(history, has_evolution("fuelLevel", anything()));
        let warned: Vec<WarningCode> = retrieved
            .warnings()
            .valid()
            .map_or_default(|warnings| warnings.iter().map(NgsiLdWarning::code).collect());
        if is_read {
            expect_that!(history, has_evolution("speed", len(eq(3))));
            expect_that!(warned, is_empty());
        } else {
            expect_that!(history, lacks_evolution("speed"));
            expect_that!(warned, elements_are![eq(&WarningCode::RevalidationFailed)]);
        }
    }
    Ok(())
}
