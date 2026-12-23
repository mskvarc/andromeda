//! A language filter is applied to the merged Entities, whichever broker holds them.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    raw_call::{call, target},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Relationship},
    query::{EntitySplitting, language_filter::LanguageFilter, q::Query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use sonic_rs::{JsonValueTrait, Value, json, pointer};

/// Pins: over a Sign broker A holds and one broker B holds, each labelled north in English and noord in Dutch, Query
/// Entities with q=label[en]=="north" and lang=nl answers both Signs, split or not, and Retrieve and Query with lang=nl
/// answer the label of both as a Property with the value noord whose lang is nl. Retrieve of the Sign at broker B with
/// join=inline and lang=nl answers the label of the Sign it names, nested, as the same Property
/// Clause: 4.15, 4.5.23.2, 5.7.1.5, 5.7.2.4, 5.7.2.5
/// Recorded: clause 5.7.2.4 applies the filters to the aggregated Entities, and clause 5.7.2.5 converts the Attributes that
/// are returned, so q reads the label as it is recorded
#[gtest]
#[tokio::test]
async fn n_fed_qry_7560_a_language_filter_is_applied_to_the_merged_entities() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sign_type = namespace.entity_type("Sign")?;
    let sign = |number: u32| -> Result<_> {
        Ok(Entity::builder()
            .id(namespace.urn("Sign", number)?)
            .entity_type(sign_type.clone())
            .language_property("label", [("en", "north"), ("nl", "noord")]))
    };
    let (here, there, beside) = (namespace.urn("Sign", 1)?, namespace.urn("Sign", 2)?, namespace.urn("Sign", 3)?);
    broker.entities().create(&sign(1)?.build()?).send().await?.done()?;
    let naming = sign(2)?.relationship("beside", Relationship::builder(beside.clone())).build()?;
    broker_b.entities().create(&naming).send().await?.done()?;
    broker_b.entities().create(&sign(3)?.build()?).send().await?.done()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(sign_type.clone()).with_id_pattern(namespace.id_pattern("Sign")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity, DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let dutch: LanguageFilter = "nl".parse()?;
    let in_dutch = || has_attribute("label", property().value("noord").lang("nl"));
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let page = reading
            .entities()
            .query()
            .entity_type(&sign_type)
            .q(r#"label[en]=="north""#.parse::<Query>()?)
            .lang(dutch.clone())
            .split_entities(splitting)
            .send()
            .await?;
        for id in [&here, &there, &beside] {
            expect_that!(page.items(), contains(has_id(id)), "{splitting:?}");
        }
        expect_that!(page.items(), each(in_dutch()), "{splitting:?}");
    }
    for id in [&here, &there] {
        let retrieved = reading.entities().retrieve(id).lang(dutch.clone()).send().await?;
        expect_that!(retrieved.body(), in_dutch(), "{id}");
    }
    // The typed model reads no lang below a nested Linked Entity, so the answer is read as received.
    let joined = target(&format!("entities/{there}"), &[("join", "inline"), ("lang", "nl")]);
    let answer = call(&broker, Method::GET, &joined, &[("Accept", "application/json")], None).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    let body: Value = sonic_rs::from_slice(answer.body())?;
    let converted = json!({"type": "Property", "value": "noord", "lang": "nl"});
    for path in [pointer!["label"].as_slice(), &pointer!["beside", "entity", "label"]] {
        expect_that!(body.pointer(path), some(eq(&converted)), "{path:?}");
    }
    Ok(())
}
