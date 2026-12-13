//! The world of the Linked Entity retrieval tests that time the remote holders of one level: a root Building on a front
//! broker whose Relationships `link1` to `link5`, each with an `objectType`, name one Building held by each of five
//! other brokers, so the front broker holds none of them and asks each holder through its registration (clause
//! 4.5.23.1). Each holder is reached through a relay of the test that holds every request until a set number are held
//! at once and then for a set time of its own, the relays counting together the requests they hold at once. The world
//! is written for the Core API or, as Temporal Evolutions with one instance each, for the Temporal API.

use crate::{
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    cleanup::{Cleanup, Removal},
    in_flight::InFlight,
    namespace::Namespace,
    outcome::{Done, Upserted},
    recording_relay::{RecordingRelay, RelayHold},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, EntityId, EntityTypeName, Property, Relationship, VocabTerm, evolution::TemporalEntity},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationId, RegistrationInfo, RegistrationManagementInfo, RegistrationMode},
};
use std::{sync::Arc, time::Duration};

/// The instant every instance of a Temporal world is observed at, inside the window its tests query.
pub const OBSERVED: &str = "2020-08-01T12:05:00Z";

/// The API a world is written and retrieved through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedApi {
    /// Entities, registered for Retrieve Entity.
    Core,
    /// Temporal Evolutions with one instance each, observed at [`OBSERVED`], registered for Retrieve Temporal
    /// Evolution of an Entity.
    Temporal,
}

/// One holder of a Linked Entity of the root.
#[derive(Debug, Clone, Copy)]
pub struct Holder {
    /// The broker holding the Linked Entity.
    pub role: BrokerRole,
    /// How long the relay before it holds each request once the requests the relays wait for are held.
    pub delay: Duration,
    /// The `management.timeout` its registration sets, in milliseconds (clause 5.2.34); `None` sets none.
    pub timeout: Option<u32>,
}

impl Holder {
    /// The broker of `role`, reached through a relay holding each request `millis` milliseconds once the requests the
    /// relays wait for are held, under a registration setting no timeout.
    #[must_use]
    pub const fn after(role: BrokerRole, millis: u64) -> Holder {
        Holder {
            role,
            delay: Duration::from_millis(millis),
            timeout: None,
        }
    }

    /// The holder, its registration giving a forwarded request `timeout` milliseconds.
    #[must_use]
    pub const fn timing_out_after(self, timeout: u32) -> Holder {
        Holder {
            timeout: Some(timeout),
            ..self
        }
    }
}

/// The root, its five Linked Entities and their holders.
#[derive(Debug)]
pub struct LinkedHolders {
    /// The root, held by the front broker.
    pub root: EntityId,
    /// The Linked Entities, in the order the root names them, the one at `n` held by the holder at `n`.
    pub targets: Vec<EntityId>,
    /// The type of the root and of every Linked Entity.
    pub building_type: EntityTypeName,
    /// The registration of each holder at the front broker, in the order of the targets.
    pub registrations: Vec<RegistrationId>,
    /// What the relays held at once.
    pub in_flight: Arc<InFlight>,
    /// The deletion of the registrations, run before the relays they name close.
    _cleanup: Cleanup,
    /// The relays, open while the registrations name them.
    _relays: Vec<RecordingRelay>,
}

impl LinkedHolders {
    /// Makes each of `holders` hold one Building through `api`, registers it at `front` through a relay holding each
    /// request until `meeting` requests are held at once and then as the holder says, and makes `front` hold the root
    /// naming the five.
    ///
    /// # Errors
    ///
    /// Fails when an identifier, an entity or a registration is refused, a relay cannot start or a broker does not
    /// answer as asked.
    pub async fn hold(front: &BrokerClient, namespace: &Namespace, api: LinkedApi, meeting: usize, holders: [Holder; 5]) -> Result<LinkedHolders> {
        let building_type = namespace.entity_type("Building")?;
        let in_flight = InFlight::gated(meeting);
        let mut cleanup = Cleanup::of(front);
        let mut targets = Vec::with_capacity(holders.len());
        let mut registrations = Vec::with_capacity(holders.len());
        let mut relays = Vec::with_capacity(holders.len());
        for (number, holder) in (1_u32..).zip(holders) {
            let target = namespace.urn("Building", number)?;
            write_target(&broker::client(holder.role)?, api, &target, &building_type, number).await?;
            let relay = RecordingRelay::holding(
                holder.role,
                RelayHold {
                    delay: holder.delay,
                    in_flight: Arc::clone(&in_flight),
                },
            )?;
            let registration_id = namespace.registration_id(number)?;
            let operation = match api {
                LinkedApi::Core => DistributedOperation::RetrieveEntity,
                LinkedApi::Temporal => DistributedOperation::RetrieveTemporal,
            };
            let management = holder
                .timeout
                .map(|timeout| RegistrationManagementInfo::builder().timeout(timeout).build())
                .transpose()?;
            let registration = CSourceRegistration::builder(relay.endpoint().clone())
                .id(registration_id.clone())
                .information([RegistrationInfo::builder()
                    .entities([EntityInfo::new(building_type.clone()).with_id(target.clone())])
                    .build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([operation])
                .maybe_management(management)
                .build()?;
            front.registrations().register(&registration).send().await?;
            // A forward to a registration left behind fails at its endpoint, and the cooldown that opens there holds
            // back a later test's registration naming the same endpoint.
            cleanup.remove(Removal::Registration(registration_id.clone()));
            targets.push(target);
            registrations.push(registration_id);
            relays.push(relay);
        }
        let root = namespace.urn("Building", "root")?;
        write_root(front, api, &root, &building_type, &targets).await?;
        Ok(LinkedHolders {
            root,
            targets,
            building_type,
            registrations,
            in_flight,
            _cleanup: cleanup,
            _relays: relays,
        })
    }
}

/// Makes `holder` hold the Building `target` through `api`, its `number` its one Property.
async fn write_target(holder: &BrokerClient, api: LinkedApi, target: &EntityId, building_type: &EntityTypeName, number: u32) -> Result<()> {
    match api {
        LinkedApi::Core => {
            let held = Entity::builder()
                .id(target.clone())
                .entity_type(building_type.clone())
                .property("number", number)
                .build()?;
            holder.entities().create(&held).send().await?.done()?;
        }
        LinkedApi::Temporal => {
            let held = TemporalEntity::builder()
                .id(target.clone())
                .entity_type(building_type.clone())
                .property("number", Property::builder(number).observed_at(OBSERVED.parse()?))
                .build()?;
            holder.temporal().create_or_update(&held).send().await?.created()?;
        }
    }
    Ok(())
}

/// Makes `front` alone hold the root `root` through `api`, its Relationship `link<n>` naming the `n`th of `targets`
/// with the `objectType` that makes it an Internal Linked Entity (clause 4.5.23.1).
async fn write_root(front: &BrokerClient, api: LinkedApi, root: &EntityId, building_type: &EntityTypeName, targets: &[EntityId]) -> Result<()> {
    let object_type = VocabTerm::from(building_type);
    match api {
        LinkedApi::Core => {
            let mut builder = Entity::builder().id(root.clone()).entity_type(building_type.clone());
            for (number, target) in (1_u32..).zip(targets) {
                builder = builder.relationship(format!("link{number}"), Relationship::builder(target.clone()).object_type(object_type.clone()));
            }
            front.entities().create(&builder.build()?).locality(Locality::Local).send().await?.done()?;
        }
        LinkedApi::Temporal => {
            let mut builder = TemporalEntity::builder().id(root.clone()).entity_type(building_type.clone());
            for (number, target) in (1_u32..).zip(targets) {
                builder = builder.relationship(
                    format!("link{number}"),
                    Relationship::builder(target.clone())
                        .object_type(object_type.clone())
                        .observed_at(OBSERVED.parse()?),
                );
            }
            front.temporal().create_or_update(&builder.build()?).send().await?.created()?;
        }
    }
    Ok(())
}
