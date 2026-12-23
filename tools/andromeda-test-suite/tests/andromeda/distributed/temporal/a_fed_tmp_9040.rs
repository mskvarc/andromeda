//! Every type of an entity aggregated over the instances of its parts is named once.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Upserted,
    shared_ponds::{depth_at, expect_aggregated_types, ponds_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::query::type_selection;

/// Pins: on a broker whose `federation.query.aggregation` is `instances`, over Ponds a source two registrations match
/// holds, Retrieve and Query as `aggregatedValues` max answer the type of Pond 1, which the source alone holds, as a
/// string, and the types Pond and Lake of Pond 2, which the broker holds as both, once each
/// Clause: 4.5.1, 4.16, 5.7.3.4, 5.7.4.4
/// Recorded: the broker asks the sources for every instance of the window in one round and aggregates them here
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9040_every_type_of_an_entity_aggregated_over_its_instances_is_named_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let source = ContextSource::start().await?;
    let (pond_type, lake_type) = (namespace.entity_type("Pond")?, namespace.entity_type("Lake")?);
    let (there_id, shared_id) = (namespace.urn("Pond", 1)?, namespace.urn("Pond", 2)?);
    broker
        .temporal()
        .create_or_update(&depth_at(&shared_id, &[&pond_type, &lake_type], 0, 1)?)
        .send()
        .await?
        .created()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    for id in [&there_id, &shared_id] {
        let held = depth_at(id, &[&pond_type], 30, 3)?;
        source
            .answer(Method::GET, &format!("{path}/{id}"), source_answer::temporal_entity(&held))
            .await?;
        source
            .answer_when(SourceRequest::new(Method::GET, path).query("id", id), source_answer::temporal_entities(&[held]))
            .await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for number in [1, 2] {
        let registration = ponds_at(&namespace, number, &pond_type, source.endpoint("a")?)?;
        broker.registrations().register(&registration).send().await?;
    }
    let ponds = type_selection::entity_type(&pond_type).build()?;
    expect_aggregated_types(&broker, &there_id, &ponds, &[&pond_type]).await?;
    expect_aggregated_types(&broker, &shared_id, &ponds, &[&pond_type, &lake_type]).await
}
