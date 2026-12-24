//! Cars parked in Garages the front broker and broker B hold a part of each, and the filters that tell the parts apart,
//! for the tests of what a hop of `q` reads of a linked Entity in parts (clauses 4.3.6.7 and 5.7.2.4).

use crate::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, EntityId, EntityTypeName, Input, Relationship, VocabTerm},
    query::{
        EntitySplitting,
        q::{self, builders::QueryBuilder},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The Cars and Garages of one namespace.
///
/// Garages 1 and 5 have a `speed` of 1 at the front broker and a `level` of 9 at broker B, Garages 2 and 6 a `level` of 9
/// at broker B alone. The front broker holds Cars 1, 2, 5 and 6, each parked in the Garage of its number, and broker B
/// Car 3, parked in Garage 1, and Car 7, parked in Garage 5. The front broker registers broker B for all of them.
pub struct SplitGarages {
    /// The type of the Cars.
    pub car_type: EntityTypeName,
    /// The namespace they are in.
    namespace: Namespace,
    /// Deletes the registration of broker B when the test ends: a forward to one left behind fails at its endpoint, and
    /// the cooldown that opens there holds back a later test's registration naming the same endpoint.
    _registration: Cleanup,
}

/// A filter over the Garages of the Cars, and the Cars it selects.
pub struct GarageFilter {
    /// The filter.
    pub q: QueryBuilder,
    /// Whether the Entities are taken to be split.
    pub splitting: EntitySplitting,
    /// The numbers of the Cars it selects.
    pub cars: &'static [u8],
}

impl SplitGarages {
    /// Registers broker B at the front broker and creates the Cars and Garages.
    ///
    /// # Errors
    ///
    /// Returns the failure of a broker to create one of them.
    pub async fn place() -> Result<SplitGarages> {
        let namespace = Namespace::fresh();
        let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
        let (car_type, garage_type) = (namespace.entity_type("Car")?, namespace.entity_type("Garage")?);
        let registered = |kind: &str| -> Result<EntityInfo> { Ok(EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)) };
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([registered("Car")?, registered("Garage")?]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let cleanup = Cleanup::of(&broker).registration(&registration_id);
        let garage = |n: u8, attribute: &str, value: i64| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Garage", n)?)
                .entity_type(garage_type.clone())
                .property(attribute, value)
                .build()?)
        };
        let car = |n: u8, garage: u8| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Car", n)?)
                .entity_type(car_type.clone())
                .relationship(
                    "park",
                    Relationship::builder(namespace.urn("Garage", garage)?).object_type(VocabTerm::from(&garage_type)),
                )
                .build()?)
        };
        let here = [garage(1, "speed", 1)?, garage(5, "speed", 1)?, car(1, 1)?, car(2, 2)?, car(5, 5)?, car(6, 6)?];
        broker.entities().batch_create(&here).send().await?.done()?;
        let at_b = [
            garage(1, "level", 9)?,
            garage(2, "level", 9)?,
            garage(5, "level", 9)?,
            garage(6, "level", 9)?,
            car(3, 1)?,
            car(7, 5)?,
        ];
        broker_b.entities().batch_create(&at_b).send().await?.done()?;
        Ok(SplitGarages {
            car_type,
            namespace,
            _registration: cleanup,
        })
    }

    /// The namespace the Cars and Garages are in.
    #[must_use]
    pub const fn namespace(&self) -> &Namespace {
        &self.namespace
    }

    /// The identifiers of the Cars of the numbers `cars`.
    ///
    /// # Errors
    ///
    /// Returns a failure when one is no identifier.
    pub fn cars(&self, cars: &[u8]) -> Result<Vec<EntityId>> {
        cars.iter().map(|n| Ok(self.namespace.urn("Car", n)?)).collect()
    }
}

impl GarageFilter {
    /// A `level` above 5, which only broker B holds, of whole and of split Entities, and of split ones a `speed` below 5,
    /// which only the front broker holds, and both together, which neither does.
    ///
    /// Of whole Entities each broker judges its own Cars by the Garage it reaches first, the one stored there.
    #[must_use]
    pub fn all() -> [GarageFilter; 4] {
        let high = || q::attr("park").linked("level").gt(5);
        let slow = || q::attr("park").linked("speed").lt(5);
        let filter = |q, splitting, cars| GarageFilter { q, splitting, cars };
        [
            filter(high(), EntitySplitting::Whole, &[2, 3, 6, 7]),
            filter(high(), EntitySplitting::Split, &[1, 2, 3, 5, 6, 7]),
            filter(slow(), EntitySplitting::Split, &[1, 3, 5, 7]),
            filter(slow().and(high()), EntitySplitting::Split, &[1, 3, 5, 7]),
        ]
    }
}
