//! A temporal filter that follows a Relationship is sent to the sources that follow one over a history, and to no other.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    model::{Property, Relationship, evolution::TemporalEntity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// The path every source answers Query Temporal Evolution at, below its prefix.
const QUERY: &str = "ngsi-ld/v1/temporal/entities";

/// Pins: under `temporal_linked_retrieval` broker E holds Vehicle 1, parked in Parking 1 of the brand x, which it holds
/// too. Two sources are registered for the Vehicles: one advertises `temporalLinkedRetrieval/0.1` and answers Vehicle 2,
/// its Parking nested in the Relationship with a Scope history, the other advertises nothing and would answer Vehicle 3.
/// Query Temporal Evolution without `splitEntities`, with a flat join of three levels and `q=parkedIn{brand}=="x"`,
/// answers Vehicles 1 and 2 as instances, as `temporalValues` and as `aggregatedValues`, and no Entity nested in
/// Vehicle 2. The first source is sent the `q` with join=inline and joinLevel=1, the second is sent no query, and a
/// warning of code 299 says so. Without the `q` the second is asked and Vehicle 3 is answered
/// Clause: 5.7.4.4, 4.9, 4.5.23, 6.3.17
/// Recorded: Andromeda extension, not v1.9.1: clause 5.7.4.4 raises `BadRequestData` when filter conditions
/// indicate the use of Linked Entity retrieval; the `temporal_linked_retrieval` extension, on broker E alone,
/// admits the hop beside a join, so a source without it answers one with 400
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7710_a_hop_is_sent_with_its_join_to_a_source_that_follows_it_and_to_no_other() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_e = broker::client(BrokerRole::E)?;
    let source = ContextSource::start().await?;
    let vehicles = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?, namespace.urn("Vehicle", 3)?];
    let parkings = [namespace.urn("Parking", 1)?, namespace.urn("Parking", 2)?, namespace.urn("Parking", 3)?];
    let (vehicle_type, parking_type) = (namespace.entity_type("Vehicle")?, namespace.entity_type("Parking")?);
    let observed = "2026-11-06T08:00:00Z";
    let parking = TemporalEntity::builder()
        .id(parkings[0].clone())
        .entity_type(parking_type.clone())
        .property("brand", Property::builder("x").observed_at(observed.parse()?))
        .build()?;
    broker_e.temporal().create_or_update(&parking).send().await?;
    let vehicle = TemporalEntity::builder()
        .id(vehicles[0].clone())
        .entity_type(vehicle_type.clone())
        .relationship("parkedIn", Relationship::builder(parkings[0].clone()).observed_at(observed.parse()?))
        .build()?;
    broker_e.temporal().create_or_update(&vehicle).send().await?;

    let json = |body: &str| source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), body);
    let registration_ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    let mut cleanups = Vec::new();
    for (position, (prefix, extras)) in [("a", r#", "contextSourceExtras": {"extensions": ["temporalLinkedRetrieval/0.1"]}"#), ("b", "")]
        .into_iter()
        .enumerate()
    {
        let identity = format!(
            r#"{{"id": "urn:ngsi-ld:ContextSourceIdentity:{prefix}", "type": "ContextSourceIdentity", "contextSourceAlias": "{prefix}", "contextSourceUptime": "PT1H", "contextSourceTimeAt": "2026-11-06T00:00:00Z"{extras}}}"#
        );
        source
            .answer(Method::GET, &format!("/{prefix}/ngsi-ld/v1/info/sourceIdentity"), json(&identity))
            .await?;
        let (vehicle, parking) = (&vehicles[position + 1], &parkings[position + 1]);
        let scope = format!(r#"[{{"type": "Property", "value": "/Madrid", "observedAt": "{observed}"}}]"#);
        let brand = format!(r#"[{{"type": "Property", "value": "x", "observedAt": "{observed}"}}]"#);
        let nested = format!(r#"{{"id": "{parking}", "type": "{parking_type}", "scope": {scope}, "brand": {brand}}}"#);
        let instances = |inside: &str| {
            format!(
                r#"[{{"id": "{vehicle}", "type": "{vehicle_type}", "parkedIn": [{{"type": "Relationship", "object": "{parking}", "observedAt": "{observed}"{inside}}}]}}]"#
            )
        };
        let aggregates = format!(
            r#"[{{"id": "{vehicle}", "type": "{vehicle_type}", "parkedIn": {{"type": "Relationship", "totalCount": [[1, "{observed}", "{observed}"]]}}}}]"#
        );
        let path = format!("/{prefix}/{QUERY}");
        let request = || SourceRequest::new(Method::GET, &path);
        source.answer_when(request().query("format", "aggregatedValues"), json(&aggregates)).await?;
        source
            .answer_when(
                request().without_query("format").query("join", "inline"),
                json(&instances(&format!(r#", "entity": {nested}"#))),
            )
            .await?;
        source
            .answer_when(request().without_query("format").without_query("join"), json(&instances("")))
            .await?;
        let registration = CSourceRegistration::builder(source.endpoint(prefix)?)
            .id(registration_ids[position].clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .operations([DistributedOperation::QueryTemporal])
            .build()?;
        broker_e.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        cleanups.push(Cleanup::of(&broker_e).registration(&registration_ids[position]));
    }

    let window = [
        ("type", vehicle_type.as_str()),
        ("timerel", "after"),
        ("timeAt", "2026-11-06T00:00:00Z"),
        ("splitEntities", "false"),
        ("join", "flat"),
        ("joinLevel", "3"),
    ];
    let held = |position: usize| format!("$[?(@.id == '{}')]", vehicles[position]);
    let hop = ("q", r#"parkedIn{brand}=="x""#);
    for (representation, instances) in [
        (&[][..], ""),
        (&[("format", "temporalValues")], ".objects"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "totalCount")], ".totalCount"),
    ] {
        let asking = [&window[..], &[hop], representation].concat();
        let answer = raw_temporal::query(&broker_e, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
        for position in [0, 1] {
            expect_that!(answer.body(), json_exists(&held(position)), "{asking:?}");
        }
        expect_that!(answer.body(), json_absent(&held(2)), "{asking:?}");
        expect_that!(answer.body(), json_absent("$..entity"), "{asking:?}");
        let warning = answer.headers().get("ngsild-warning").and_then(|warning| warning.to_str().ok());
        let named = format!("{} was not asked", registration_ids[1]);
        expect_that!(warning, some(all!(starts_with("299 "), contains_substring(named.as_str()))), "{asking:?}");
        let instances = format!("{}.parkedIn{instances}", held(1));
        expect_that!(answer.body(), json_count(&instances, 1), "{asking:?}");
    }
    let sent = SourceRequest::new(Method::GET, &format!("/a/{QUERY}"))
        .query("q", hop.1)
        .query("join", "inline")
        .query("joinLevel", "1");
    let asked = source.received_on(Method::GET, &format!("/a/{QUERY}")).await?.len();
    expect_that!(asked, ge(3));
    expect_that!(source.received_matching(&sent).await?, len(eq(asked)));
    expect_that!(source.received_on(Method::GET, &format!("/b/{QUERY}")).await?, len(eq(0)));

    let answer = raw_temporal::query(&broker_e, &window).await?;
    expect_that!(answer.body(), json_exists(&held(2)));
    let bare = SourceRequest::new(Method::GET, &format!("/b/{QUERY}")).without_query("join");
    expect_that!(source.received_matching(&bare).await?, len(eq(1)));
    Ok(())
}
