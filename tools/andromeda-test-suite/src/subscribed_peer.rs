//! Peer broker B registered on another broker as an inclusive Context Source of subscriptions, so the other broker places
//! its copies at a broker that evaluates them and notifies it as clause 5.8.6 has it.

use crate::{broker, broker::BrokerClient, namespace::Namespace, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode};

/// The operations that place, update and withdraw a subscription copy at a source.
pub const COPY_OPERATIONS: [DistributedOperation; 3] = [
    DistributedOperation::CreateSubscription,
    DistributedOperation::UpdateSubscription,
    DistributedOperation::DeleteSubscription,
];

/// Registers broker B on `broker` for the `kind` identifiers and type of the test, naming the Property `property` when
/// there is one, with the operations that place, update and withdraw a subscription copy there.
///
/// # Errors
///
/// Returns the failure to name the peer or to register it.
pub async fn register_subscribed_peer(broker: &BrokerClient, namespace: &Namespace, kind: &str, property: Option<&str>) -> Result<()> {
    let information = RegistrationInfo::builder().entities([EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)]);
    let information = match property {
        Some(property) => information.property_names([property]).build()?,
        None => information.build()?,
    };
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id("b")?)
        .information([information])
        .mode(RegistrationMode::Inclusive)
        .operations(COPY_OPERATIONS)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    Ok(())
}
