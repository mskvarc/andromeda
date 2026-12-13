//! First writes sent at the same moment, each into a Tenant that does not exist yet, and the Tenants they create
//! (clause 5.5.10): one scenario a broker answers the same whether it reaches PostgreSQL directly or through a
//! transaction pooler, so each stack runs it with its own broker.
//!
//! A burst of first writes saturates the admission of the tenants it creates, so the broker answers 503 naming a
//! delay in `Retry-After` until each tenant is built; a first write is sent again after that delay until the delivery
//! deadline, and only the answer that is no such 503 is checked.

use crate::{broker::BrokerClient, identity_matcher::has_id, load_outcome::LoadOutcome, namespace::Namespace, paced_resend::resent_while_paced};
use futures::future::join_all;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, Input, NgsiLdMediaType},
};

/// Sends `entity` as one Create Entity to `client`, again while the broker answers 503 naming a delay in
/// `Retry-After`, until the delivery deadline.
pub async fn create_until_admitted(client: &BrokerClient, entity: &Entity<Input>) -> LoadOutcome {
    LoadOutcome::of(&resent_while_paced(async || client.with_responses().entities().create(entity).send().await).await)
}

/// Sends one Create Entity of the same Device into each of `tenants` Tenants named `<namespace>-<n>`, none of which
/// exists yet, all starting at the same moment through `broker`, and expects each to answer 201 and each Tenant then
/// to hold exactly the Device written into it.
///
/// # Errors
///
/// Fails when a name does not parse, the Device cannot be built or a query of a Tenant is refused.
pub async fn expect_first_writes_create_their_tenants(broker: &BrokerClient, namespace: &Namespace, tenants: usize) -> Result<()> {
    let device_type = namespace.entity_type("Device")?;
    let device_id = namespace.urn("Device", 1)?;
    let device = Entity::builder()
        .id(device_id.clone()) // clone: the id is compared again after the Device is built
        .entity_type(device_type.clone()) // clone: the type is queried again after the Device is built
        .property("reading", 1)
        .build()?;
    let clients = (0..tenants)
        .map(|index| Ok(broker.with_tenant(namespace.numbered_tenant(index)?)))
        .collect::<Result<Vec<_>>>()?;
    let answers = join_all(clients.iter().map(|client| create_until_admitted(client, &device))).await;
    expect_that!(
        answers.iter().map(LoadOutcome::status).collect::<Vec<_>>(),
        each(some(eq(&StatusCode::CREATED)))
    );
    for client in &clients {
        let listed = client
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&device_type)
            .send()
            .await?;
        expect_that!(listed.items(), elements_are![has_id(&device_id)]);
    }
    Ok(())
}
