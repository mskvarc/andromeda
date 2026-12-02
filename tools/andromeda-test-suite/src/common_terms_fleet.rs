//! A fleet of Vehicles over which `speed>107;status=="moving"` is a conjunction of two common terms (clause 4.9), and
//! the pages the query answers: the counted page of every match, the pages of a cursor walk and every page by offset.
//!
//! `speed` cycles from 0 to 199 with the identifier and `status` is "moving" on every second Vehicle, so each term's
//! index entries pass the 1 000 a leading read counts before the page walks, the 1 656 `speed` candidates fit the
//! 10 000 a keyed read hands its page, and the 828 matches lie spread through the identifier order, enough for the
//! walks to answer the first pages and too few for them to reach the last.

use crate::{
    broker::BrokerClient,
    cursor_walk::{CountedPages, counted_pages},
    namespace::Namespace,
    vehicle_fleet::create_current,
};
use googletest::Result as TestResult;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::{AttributeName, Entity, EntityId, EntityTypeName, Lossless, NgsiLdMediaType},
    query::{
        Locality,
        builders::SelectorTypeBuilder,
        q::{self, builders::QueryBuilder},
    },
};

/// How many Vehicles the fleet holds.
pub const VEHICLES: u32 = 3_600;

/// How many Vehicles both terms keep.
pub const MATCHES: u32 = 828;

/// How many Vehicles `speed>107` keeps.
pub const FAST: u32 = 1_656;

/// The page size of every uncounted page read.
pub const PAGE: u32 = 100;

/// The rows of `current_attributes` the fleet writes: a `speed` and a `status` instance per Vehicle.
pub const INSTANCES: u64 = 7_200;

/// The speeds `speed` cycles through with the identifier.
const SPEEDS: u32 = 200;

/// The speed every match exceeds.
const LIMIT: i64 = 107;

/// The status every second Vehicle holds, and every match.
const MOVING: &str = "moving";

/// The status every other Vehicle holds.
const STOPPED: &str = "stopped";

/// The speed of the Vehicle at `index` in identifier order.
const fn speed(index: u32) -> u32 {
    index % SPEEDS
}

/// Whether the Vehicle at `index` in identifier order is moving.
const fn moving(index: u32) -> bool {
    index.is_multiple_of(2)
}

/// Whether both terms keep the Vehicle at `index` in identifier order.
fn matches(index: u32) -> bool {
    i64::from(speed(index)) > LIMIT && moving(index)
}

/// The created fleet.
#[derive(Debug)]
pub struct CommonTermsFleet {
    /// The type every Vehicle has, of the fleet's namespace.
    pub vehicle_type: EntityTypeName,
    /// The Attribute holding the speed, of the fleet's namespace.
    pub speed: AttributeName,
    /// The Attribute holding the status, of the fleet's namespace.
    pub status: AttributeName,
    /// The Vehicles both terms keep, in identifier order.
    pub matching: Vec<EntityId>,
}

impl CommonTermsFleet {
    /// Creates on `broker` the fleet of `namespace`: [`VEHICLES`] Vehicles identified by a zero-padded index, so
    /// identifier order is index order, each with a `speed` of its index modulo 200 and a `status` of "moving" at an
    /// even index and "stopped" at an odd one.
    ///
    /// # Errors
    ///
    /// Returns the error of an identifier, a Vehicle or a Batch Create that fails.
    pub async fn create(broker: &BrokerClient, namespace: &Namespace) -> TestResult<CommonTermsFleet> {
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let speed_name = namespace.attribute("speed")?;
        let status_name = namespace.attribute("status")?;
        let mut entities = Vec::new();
        let mut matching = Vec::new();
        for index in 0..VEHICLES {
            let id = namespace.urn("Vehicle", format!("{index:05}"))?;
            if matches(index) {
                matching.push(id.clone());
            }
            entities.push(
                Entity::builder()
                    .id(id)
                    .entity_type(vehicle_type.clone())
                    .property(speed_name.clone(), i64::from(speed(index)))
                    .property(status_name.clone(), if moving(index) { MOVING } else { STOPPED })
                    .build()?,
            );
        }
        create_current(broker.entities(), &entities).await?;
        Ok(CommonTermsFleet {
            vehicle_type,
            speed: speed_name,
            status: status_name,
            matching,
        })
    }

    /// The pages `broker` answers for the Vehicles of the fleet's type that both terms keep, each read locally as
    /// JSON: the counted page, and the pages of [`PAGE`] by cursor and at the offsets 0, [`PAGE`], and so on up to the
    /// last match.
    ///
    /// # Errors
    ///
    /// Returns the error of a query that cannot be written, sent or read.
    pub async fn pages(&self, broker: &BrokerClient) -> TestResult<CountedPages> {
        let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
        let selector = SelectorTypeBuilder::from(&self.vehicle_type).build()?;
        let conjunction = self.conjunction().build()?;
        let walk = QueryEntities::builder()
            .entity_type(&selector)
            .q(&conjunction)
            .locality(Locality::Local)
            .limit(PAGE)
            .format(Lossless::Normalized)
            .build();
        Ok(counted_pages(&json, &walk, (0..MATCHES).step_by(usize::try_from(PAGE)?)).await?)
    }

    /// `speed>107;status=="moving"` over the fleet's Attributes.
    fn conjunction(&self) -> QueryBuilder {
        q::attr(&self.speed).gt(LIMIT).and(q::attr(&self.status).eq(MOVING))
    }
}

#[cfg(test)]
mod tests {
    use crate::common_terms_fleet::{FAST, MATCHES, VEHICLES, matches, speed};
    use googletest::prelude::*;

    /// 92 of every 200 speeds pass 107 and 46 of those are even, over 18 cycles.
    #[gtest]
    fn the_conjunction_keeps_828_of_3600_vehicles() {
        expect_that!((0..VEHICLES).filter(|&index| speed(index) > 107).count(), eq(usize::try_from(FAST).unwrap()));
        expect_that!((0..VEHICLES).filter(|&index| matches(index)).count(), eq(usize::try_from(MATCHES).unwrap()));
    }

    /// The short walk keeps 230 matches among the first 1 000 Vehicles: the first page and its lookahead fill
    /// there, the last page's 901 do not.
    #[gtest]
    fn the_short_walk_fills_the_first_page_and_not_the_last() {
        expect_that!((0..1_000).filter(|&index| matches(index)).count(), eq(230));
    }
}
