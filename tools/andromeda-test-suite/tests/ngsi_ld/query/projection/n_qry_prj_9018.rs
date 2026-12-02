//! A page under pick follows every write that changes which Entities carry a picked Attribute.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker::{self, BrokerClient},
    entity_matcher::has_instance,
    eventually::retried,
    instant_ahead::seconds_ahead,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::InstanceSelection},
    model::{AttributeName, Entity, EntityFragment, EntityTypeName, NgsiLdMediaType, Property},
    query::projection::Projection,
};
use std::collections::BTreeSet;

/// How many Buses the test writes.
const BUSES: u32 = 300;

/// The offset of the page every step reads.
const OFFSET: u32 = 250;

/// How many Buses a page holds.
const PAGE: u32 = 100;

/// The Bus carrying a second `speed` instance under a `datasetId`.
const TWO_INSTANCES: u32 = 280;

/// The Bus whose `speed` expires in the test.
const EXPIRING: u32 = 270;

/// The identifier suffix of the Bus numbered `n`, whose `speed` holds `n`, so a projected Bus that answers without its
/// `id` still says which it is.
fn label(n: u32) -> String {
    format!("b{n:04}")
}

/// Verifies that the page of the Buses of `bus_type` under `pick=speed` at [`OFFSET`] holds exactly the Buses `carriers`
/// numbers from that position on, in identifier order, after `step`.
async fn verify_page(tenant: &BrokerClient, bus_type: &EntityTypeName, carriers: &BTreeSet<u32>, step: &str) -> Result<()> {
    let page = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query_projected()
        .entity_type(bus_type)
        .pick("speed".parse::<Projection>()?)
        .limit(PAGE)
        .offset(OFFSET)
        .send()
        .await?;
    let expected: Vec<u32> = carriers.iter().copied().skip(usize::try_from(OFFSET)?).take(usize::try_from(PAGE)?).collect();
    verify_that!(page.items(), len(eq(expected.len()))).with_failure_message(|| step.to_owned())?;
    for (position, n) in expected.into_iter().enumerate() {
        verify_that!(page.items(), nth(position, has_instance("speed", any_attribute().value(n))))
            .with_failure_message(|| format!("{step}: position {position}"))?;
    }
    Ok(())
}

/// Pins: over 300 Buses each carrying `speed`, Query Entities with pick=speed, limit 100 and offset 250 answers the
/// Buses that carry `speed` from that position on in identifier order after each write: all 300 at first; without the
/// Bus whose `speed` is deleted; with it once `speed` is appended again; without the Bus whose only `speed` has
/// expired, whether or not the expiry sweep has removed it yet; with it once `speed` is appended over the expired
/// instance; with the Bus whose default instance is deleted while its `datasetId` instance stands; without it once
/// that instance is deleted too; without a Bus created with no `speed` until `speed` is appended to it; and without a
/// deleted Bus
/// Clause: 4.21, 4.22, 5.5.9, 5.6.3, 5.6.5, 5.6.6, 5.7.2.5
/// Tenant: private (whether every Bus carries `speed` is read across the tenant, which the shared tenant's other
/// Entities and their expiring instances would decide too)
#[gtest]
#[tokio::test]
async fn n_qry_prj_9018_a_pick_page_follows_each_write_that_changes_which_entities_carry_a_picked_attribute() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let tenant = broker::private_tenant(&broker, &namespace).await?;
    let bus_type = namespace.entity_type("Bus")?;
    let speed: AttributeName = "speed".parse()?;
    let survey = namespace.dataset_id("Dataset", "survey")?;
    let mut buses = Vec::new();
    for n in 0..BUSES {
        let bus = Entity::builder()
            .id(namespace.urn("Bus", label(n))?)
            .entity_type(bus_type.clone())
            .property("speed", n);
        let bus = if n == TWO_INSTANCES {
            bus.property("speed", Property::builder(n).dataset_id(survey.clone()))
        } else {
            bus
        };
        buses.push(bus.build()?);
    }
    tenant.entities().batch_create(&buses).send().await?.done()?;
    let mut carriers: BTreeSet<u32> = (0..BUSES).collect();
    verify_page(&tenant, &bus_type, &carriers, "every Bus carries speed").await?;

    let bus_260 = namespace.urn("Bus", label(260))?;
    tenant.entities().delete_attribute(&bus_260, &speed).send().await?.done()?;
    carriers.remove(&260);
    verify_page(&tenant, &bus_type, &carriers, "speed deleted").await?;

    let speed_again = EntityFragment::builder().property("speed", 260).build()?;
    tenant.entities().append_attributes(&bus_260, &speed_again).send().await?.done()?;
    carriers.insert(260);
    verify_page(&tenant, &bus_type, &carriers, "speed appended again").await?;

    let expires_at = seconds_ahead(3);
    let bus_expiring = namespace.urn("Bus", label(EXPIRING))?;
    let expiring = EntityFragment::builder()
        .property("speed", Property::builder(EXPIRING).expires_at(expires_at.parse()?))
        .build()?;
    tenant.entities().append_attributes(&bus_expiring, &expiring).send().await?.done()?;
    let clock_id = namespace.urn("Clock", "expiry")?;
    let clock = Entity::builder()
        .id(clock_id.clone())
        .entity_type(namespace.entity_type("Clock")?)
        .expires_at(expires_at.parse()?)
        .build()?;
    tenant.entities().create(&clock).send().await?.done()?;
    // The Clock ends at the instant `speed` does. Its 404 says the broker's clock is past it without asking the page,
    // which one retried read would let answer wrongly until the sweep corrects it.
    retried(async || {
        let answer = tenant
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&clock_id)
            .send()
            .await;
        verify_that!(&answer, answered(StatusCode::NOT_FOUND))?;
        Ok(())
    })
    .await?;
    let standing: BTreeSet<u32> = carriers.iter().copied().filter(|n| *n != EXPIRING).collect();
    verify_page(&tenant, &bus_type, &standing, "speed expired").await?;

    let renewed = EntityFragment::builder().property("speed", EXPIRING).build()?;
    tenant.entities().append_attributes(&bus_expiring, &renewed).send().await?.done()?;
    verify_page(&tenant, &bus_type, &carriers, "speed appended over the expired instance").await?;

    let bus_280 = namespace.urn("Bus", label(TWO_INSTANCES))?;
    tenant.entities().delete_attribute(&bus_280, &speed).send().await?.done()?;
    verify_page(&tenant, &bus_type, &carriers, "the default instance deleted").await?;

    tenant
        .entities()
        .delete_attribute(&bus_280, &speed)
        .instances(InstanceSelection::Dataset(&survey))
        .send()
        .await?
        .done()?;
    carriers.remove(&TWO_INSTANCES);
    verify_page(&tenant, &bus_type, &carriers, "the dataset instance deleted").await?;

    let bus_300 = namespace.urn("Bus", label(BUSES))?;
    let unmeasured = Entity::builder()
        .id(bus_300.clone())
        .entity_type(bus_type.clone())
        .property("name", label(BUSES))
        .build()?;
    tenant.entities().create(&unmeasured).send().await?.done()?;
    verify_page(&tenant, &bus_type, &carriers, "a Bus created with no speed").await?;

    let measured = EntityFragment::builder().property("speed", BUSES).build()?;
    tenant.entities().append_attributes(&bus_300, &measured).send().await?.done()?;
    carriers.insert(BUSES);
    verify_page(&tenant, &bus_type, &carriers, "speed appended to it").await?;

    tenant.entities().delete(&namespace.urn("Bus", label(290))?).send().await?.done()?;
    carriers.remove(&290);
    verify_page(&tenant, &bus_type, &carriers, "a Bus deleted").await?;
    Ok(())
}
