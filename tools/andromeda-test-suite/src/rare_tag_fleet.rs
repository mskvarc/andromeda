//! A fleet of Vehicles inside one square, [`TAGGED`] of them carrying a rare `tag` and every other a common one, and
//! the pages a query for the rare tag within the square answers (clauses 4.9 and 4.10): the counted page of every
//! match, the pages of a cursor walk and the first two pages by offset.
//!
//! The Vehicles outnumber the 10 000 box hits a geo read hands its page, and the tagged ones fit the 10 000 candidates
//! a keyed read hands it, so an uncounted page is cut from the pattern's candidates. A page of a hundred and the row
//! past it finds too few tagged Vehicles among the first 1 000 it walks to fill or to walk on.

use crate::{
    broker::BrokerClient,
    cursor_walk::{CountedPages, counted_pages},
    namespace::Namespace,
    rectangle_polygon::rectangle_polygon,
    vehicle_fleet::create_current,
};
use googletest::Result as TestResult;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryEntities},
    model::{
        AttributeName,
        Entity,
        EntityId,
        EntityTypeName,
        Lossless,
        NgsiLdMediaType,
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
        create_current(broker.entities(), &entities).await?;
        Ok(RareTagFleet { vehicle_type, tag, tagged })
    }

    /// The pages `broker` answers for the Vehicles of the fleet's type within a Polygon holding the grid whose tag
    /// matches the rare one, each read locally as JSON: the counted page, and the pages of [`PAGE`] by cursor and at
    /// offsets 0 and [`PAGE`].
    ///
    /// # Errors
    ///
    /// Returns the error of a query that cannot be written, sent or read.
    pub async fn pages(&self, broker: &BrokerClient) -> TestResult<CountedPages> {
        let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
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
        Ok(counted_pages(&json, &walk, [0, PAGE]).await?)
    }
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
