//! A fleet of Vehicles inside one square, [`TAGGED`] of them carrying a rare `tag` and every other a common one, and
//! the pages a query for the rare tag within the square answers (clauses 4.9 and 4.10): the counted page of every
//! match, the pages of a cursor walk and the first two pages by offset.
//!
//! The Vehicles outnumber the 10 000 box hits a geo read hands its page, and the tagged ones fit the 10 000 candidates
//! a keyed read hands it, so an uncounted page is cut from the pattern's candidates. A page of a hundred and the row
//! past it finds too few tagged Vehicles among the first 1 000 it walks to fill or to walk on.

use crate::{broker::BrokerClient, cursor_walk, namespace::Namespace, outcome::Done, rectangle_polygon::rectangle_polygon};
use googletest::Result as TestResult;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{QueryEntities, ResultsCount},
    },
    model::{
        AttributeName,
        Entity,
        EntityId,
        EntityTypeName,
        Lossless,
        NgsiLdMediaType,
        Output,
        geometry::{Position, Shape},
    },
    query::{Locality, builders::SelectorTypeBuilder, geoquery, q},
};

/// How many Vehicles the fleet holds.
pub const VEHICLES: u32 = 10_500;

/// How many Vehicles carry the rare tag.
pub const TAGGED: u32 = 200;

/// The page size of every uncounted page read.
pub const PAGE: u32 = 100;

/// The tag one Vehicle in about fifty carries.
const RARE: &str = "v42z";

/// The tag every other Vehicle carries, sharing no trigram with [`RARE`].
const COMMON: &str = "x00y";

/// How many Vehicles one Batch Create carries.
const BATCH: usize = 1_000;

/// The columns of the grid the Vehicles stand on, in identifier order column by column.
const COLUMNS: u32 = 105;

/// The rows of the grid.
const ROWS: u32 = 100;

/// The degrees between two neighbours of the grid, along either axis.
const SPACING: f64 = 0.0001;

/// The south-west point of the grid, as longitude and latitude.
const SOUTH_WEST: (f64, f64) = (14.40, 46.00);

/// The stride between two tagged Vehicles spread through the identifier order.
const STRIDE: u32 = 52;

/// Where the tagged Vehicles stand in identifier order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Every 52nd identifier from the 52nd, 19 of them among the first 1 000.
    Spread,
    /// The last [`TAGGED`] identifiers, none among the first 10 300.
    AtTheEnd,
}

impl Placement {
    /// Whether the Vehicle at `index` in identifier order carries the rare tag.
    const fn tags(self, index: u32) -> bool {
        match self {
            Placement::Spread => index % STRIDE == STRIDE - 1 && index / STRIDE < TAGGED,
            Placement::AtTheEnd => index >= VEHICLES - TAGGED,
        }
    }
}

/// The created fleet.
#[derive(Debug)]
pub struct RareTagFleet {
    /// The type every Vehicle has, of the fleet's namespace.
    pub vehicle_type: EntityTypeName,
    /// The Attribute holding the tag, of the fleet's namespace.
    pub tag: AttributeName,
    /// The Vehicles carrying the rare tag, in identifier order.
    pub tagged: Vec<EntityId>,
}

/// The pages a query for the rare tag within the square answers.
#[derive(Debug)]
pub struct RareTagPages {
    /// The identifiers of the page of `count=true` and `limit=1000`, which holds every match.
    pub counted: Vec<EntityId>,
    /// The total that page reports.
    pub total: Option<u64>,
    /// The identifiers of each page of the cursor walk of [`PAGE`] at a time, from its first to the one linking no
    /// next page.
    pub walked: Vec<Vec<EntityId>>,
    /// The identifiers of the pages of [`PAGE`] at offsets 0 and [`PAGE`].
    pub by_offset: [Vec<EntityId>; 2],
}

impl RareTagFleet {
    /// Creates on `broker` the fleet of `namespace`: [`VEHICLES`] Vehicles identified by a zero-padded index, so
    /// identifier order is index order, on a grid 0.0001 degrees apart from (14.40, 46.00), the rare tag placed as
    /// `placement` says.
    ///
    /// # Errors
    ///
    /// Returns the error of an identifier, a position, a Vehicle or a Batch Create that fails.
    pub async fn create(broker: &BrokerClient, namespace: &Namespace, placement: Placement) -> TestResult<RareTagFleet> {
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let tag = namespace.attribute("tag")?;
        let mut entities = Vec::new();
        let mut tagged = Vec::new();
        for index in 0..VEHICLES {
            let id = namespace.urn("Vehicle", format!("{index:05}"))?;
            let at = Position::try_new(
                SOUTH_WEST.0 + SPACING * f64::from(index / ROWS),
                SOUTH_WEST.1 + SPACING * f64::from(index % ROWS),
            )?;
            let value = if placement.tags(index) {
                tagged.push(id.clone());
                RARE
            } else {
                COMMON
            };
            entities.push(
                Entity::builder()
                    .id(id)
                    .entity_type(vehicle_type.clone())
                    .property(tag.clone(), value)
                    .geo_property("location", Shape::Point(at))
                    .build()?,
            );
        }
        for batch in entities.chunks(BATCH) {
            broker.entities().batch_create(batch).send().await?.done()?;
        }
        Ok(RareTagFleet { vehicle_type, tag, tagged })
    }

    /// The pages `broker` answers for the Vehicles of the fleet's type within a Polygon holding the grid whose tag
    /// matches the rare one, each read locally as JSON.
    ///
    /// # Errors
    ///
    /// Returns the error of a query that cannot be written, sent or read.
    pub async fn pages(&self, broker: &BrokerClient) -> TestResult<RareTagPages> {
        let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
        let counted = json
            .entities()
            .query()
            .entity_type(&self.vehicle_type)
            .geo_q(geoquery::within(square()?))
            .q(q::attr(&self.tag).matches(RARE))
            .locality(Locality::Local)
            .limit(1000)
            .count(ResultsCount::Include)
            .send()
            .await?;
        let selector = SelectorTypeBuilder::from(&self.vehicle_type).build()?;
        let within = geoquery::within(square()?).build()?;
        let rare = q::attr(&self.tag).matches(RARE).build()?;
        let walk = QueryEntities::builder()
            .entity_type(&selector)
            .geo_q(&within)
            .q(&rare)
            .locality(Locality::Local)
            .limit(PAGE)
            .format(Lossless::Normalized)
            .build();
        let walked = cursor_walk::walked_pages(&json, &walk).await?;
        let mut by_offset = [Vec::new(), Vec::new()];
        for (page, offset) in by_offset.iter_mut().zip([0, PAGE]) {
            let answered = json
                .entities()
                .query()
                .entity_type(&self.vehicle_type)
                .geo_q(geoquery::within(square()?))
                .q(q::attr(&self.tag).matches(RARE))
                .locality(Locality::Local)
                .limit(PAGE)
                .offset(offset)
                .send()
                .await?;
            *page = ids(answered.items());
        }
        Ok(RareTagPages {
            counted: ids(counted.items()),
            total: counted.total(),
            walked: walked.iter().map(|page| ids(page)).collect(),
            by_offset,
        })
    }
}

/// The identifiers of `entities`, in their order.
fn ids(entities: &[Entity<Output>]) -> Vec<EntityId> {
    entities.iter().map(|entity| entity.id.clone()).collect()
}

/// The square holding every Vehicle of the fleet, its sides half a spacing outside the grid.
fn square() -> TestResult<Shape> {
    let (west, south) = (SOUTH_WEST.0 - SPACING / 2.0, SOUTH_WEST.1 - SPACING / 2.0);
    Ok(rectangle_polygon(
        west,
        south,
        west + SPACING * f64::from(COLUMNS),
        south + SPACING * f64::from(ROWS),
    )?)
}

#[cfg(test)]
mod tests {
    use crate::rare_tag_fleet::{COLUMNS, Placement, ROWS, TAGGED, VEHICLES};
    use googletest::prelude::*;

    #[gtest]
    fn the_grid_holds_every_vehicle() {
        expect_that!(COLUMNS * ROWS, eq(VEHICLES));
    }

    /// The spread tags stand at 52k + 51 for k below 200, 19 of them below 1 000, and the tags at the end at the
    /// last 200 indexes.
    #[gtest]
    fn each_placement_tags_two_hundred_vehicles() {
        for placement in [Placement::Spread, Placement::AtTheEnd] {
            expect_that!((0..VEHICLES).filter(|&index| placement.tags(index)).count(), eq(200));
        }
        expect_that!((0..1_000).filter(|&index| Placement::Spread.tags(index)).count(), eq(19));
        expect_that!((0..VEHICLES - TAGGED).filter(|&index| Placement::AtTheEnd.tags(index)).count(), eq(0));
    }
}
