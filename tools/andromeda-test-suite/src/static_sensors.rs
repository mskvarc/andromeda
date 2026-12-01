//! The static Sensors of the temporal bucket tests: twenty Sensors at fixed points in a square 0.004 degree wide, each
//! reporting its `location` every quarter of an hour for seven days, and fifty more elsewhere, so a window over the
//! week meets 13 440 bucket rows of the square and a type beside them has to find its own matches.
//!
//! The week opens at 2026-03-02T00:00:00Z. Each Sensor's history is written in requests of 96 observations, a day.

use crate::{
    broker::BrokerClient,
    namespace::{Namespace, NamespaceError},
    outcome::{OtherSuccess, Upserted},
    rectangle_polygon::rectangle_polygon,
};
use chrono::DateTime as ChronoDateTime;
use ngsi_ld::{
    client::{ClientError, ReqwestError},
    http::TemporalUpsertOutcome,
    model::{
        BuildError,
        DateTime,
        EntityId,
        EntityTypeName,
        GeoProperty,
        Input,
        TemporalError,
        evolution::TemporalEntity,
        geometry::{GeometryError, Position, Shape},
    },
};
use std::ops::Range;

/// The seconds from the Unix epoch to the opening of the week, 2026-03-02T00:00:00Z.
const WEEK_START: i64 = 1_772_409_600;

/// The seconds between two observations of a Sensor.
const OBSERVATION_INTERVAL: i64 = 15 * 60;

/// The seconds in a day.
const DAY: i64 = 24 * 60 * 60;

/// The observations a Sensor reports in a week.
const OBSERVATIONS_A_WEEK: i64 = 7 * DAY / OBSERVATION_INTERVAL;

/// The observations a Sensor outside the square reports, a day's.
const OBSERVATIONS_A_DAY: i64 = DAY / OBSERVATION_INTERVAL;

/// The observations one request writes, a day's.
const OBSERVATIONS_PER_REQUEST: usize = 96;

/// How many Sensors stand inside the square.
pub const SENSORS_INSIDE: u32 = 20;

/// How many Sensors stand elsewhere.
pub const SENSORS_ELSEWHERE: u32 = 50;

/// Why the Sensors could not be written.
#[derive(Debug, thiserror::Error)]
pub enum StaticSensorsError {
    /// A name or identifier is invalid.
    #[error(transparent)]
    Namespace(#[from] NamespaceError),
    /// An instant is invalid.
    #[error(transparent)]
    Instant(#[from] TemporalError),
    /// An instant is outside the range of the clock.
    #[error("{0} seconds from the epoch is not an instant")]
    OutOfRange(i64),
    /// A position or area is invalid.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    /// An entity is invalid.
    #[error(transparent)]
    Build(#[from] BuildError),
    /// The broker answered another success than the write's.
    #[error(transparent)]
    Outcome(#[from] OtherSuccess<TemporalUpsertOutcome>),
    /// The broker refused a write.
    #[error("the broker refused a write")]
    Client(#[source] Box<ClientError<ReqwestError>>),
}

/// The Sensors a test wrote.
#[derive(Debug, Clone)]
pub struct StaticSensors {
    /// The type of every Sensor.
    pub sensor_type: EntityTypeName,
    /// The identifiers of the Sensors inside the square.
    pub inside: Vec<EntityId>,
}

/// The instant `seconds` after the opening of the week.
///
/// # Errors
///
/// Returns [`StaticSensorsError`] when the offset is outside the range of the clock.
pub fn week_instant(seconds: i64) -> Result<DateTime, StaticSensorsError> {
    let at = WEEK_START + seconds;
    let instant = ChronoDateTime::from_timestamp(at, 0).ok_or(StaticSensorsError::OutOfRange(at))?;
    Ok(instant.format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?)
}

/// The instant `hours` hours after the opening of the week.
///
/// # Errors
///
/// Returns [`StaticSensorsError`] when the offset is outside the range of the clock.
pub fn week_hour(hours: i64) -> Result<DateTime, StaticSensorsError> {
    week_instant(hours * 60 * 60)
}

/// The square the Sensors inside stand in, between 4.500 and 4.504 east and 52.500 and 52.504 north.
///
/// # Errors
///
/// Returns [`GeometryError`] when a corner is not a position, which none is.
pub fn square() -> Result<Shape, GeometryError> {
    rectangle_polygon(4.5, 52.5, 4.504, 52.504)
}

/// The position of the Sensor `index` inside the square (4.500 to 4.504, 52.500 to 52.504).
///
/// # Errors
///
/// Returns [`GeometryError`] when the position is not a position, which it never is.
pub fn inside_position(index: u32) -> Result<Position, GeometryError> {
    Position::try_new(f64::from(45_005 + index) / 10_000.0, f64::from(525_005 + index) / 10_000.0)
}

/// A position the square does not hold, `index` steps of 0.001 degree east along a line 0.1 degree north of it.
///
/// # Errors
///
/// Returns [`GeometryError`] when the position is not a position, which it never is.
pub fn elsewhere_position(index: u32) -> Result<Position, GeometryError> {
    Position::try_new(f64::from(46_000 + 10 * index) / 10_000.0, 52.6)
}

/// Writes a Sensor `id` of `sensor_type` reporting `location` at `position` for the `observations` (their numbers
/// from the opening of the week, a quarter of an hour apart), in requests of a day.
async fn write_history(
    client: &BrokerClient,
    sensor_type: &EntityTypeName,
    id: &EntityId,
    position: &Position,
    observations: Range<i64>,
) -> Result<(), StaticSensorsError> {
    let steps: Vec<i64> = observations.collect();
    for (request, chunk) in steps.chunks(OBSERVATIONS_PER_REQUEST).enumerate() {
        let builder = chunk.iter().try_fold(
            TemporalEntity::<Input>::builder().id(id.clone()).entity_type(sensor_type.clone()),
            |builder, step| -> Result<_, StaticSensorsError> {
                Ok(builder.geo_property(
                    "location",
                    GeoProperty::builder(Shape::Point(position.clone())).observed_at(week_instant(step * OBSERVATION_INTERVAL)?),
                ))
            },
        )?;
        let outcome = client
            .temporal()
            .create_or_update(&builder.build()?)
            .send()
            .await
            .map_err(|error| StaticSensorsError::Client(Box::new(error)))?;
        if request == 0 {
            outcome.created()?;
        } else {
            outcome.updated()?;
        }
    }
    Ok(())
}

/// Writes the Sensors of the namespace: [`SENSORS_INSIDE`] of them inside the square with a week of observations
/// each, [`SENSORS_ELSEWHERE`] outside it with a day.
///
/// # Errors
///
/// Returns [`StaticSensorsError`] when an entity is invalid or the broker refuses a write.
pub async fn write_static_sensors(client: &BrokerClient, namespace: &Namespace) -> Result<StaticSensors, StaticSensorsError> {
    let sensor_type = namespace.entity_type("Sensor")?;
    let mut inside = Vec::new();
    for index in 0..SENSORS_INSIDE {
        let id = namespace.urn("Sensor", format!("inside-{index:02}"))?;
        write_history(client, &sensor_type, &id, &inside_position(index)?, 0..OBSERVATIONS_A_WEEK).await?;
        inside.push(id);
    }
    for index in 0..SENSORS_ELSEWHERE {
        let id = namespace.urn("Sensor", format!("elsewhere-{index:02}"))?;
        write_history(client, &sensor_type, &id, &elsewhere_position(index)?, 0..OBSERVATIONS_A_DAY).await?;
    }
    Ok(StaticSensors { sensor_type, inside })
}

#[cfg(test)]
mod tests {
    use crate::static_sensors::{OBSERVATIONS_A_WEEK, SENSORS_ELSEWHERE, SENSORS_INSIDE, elsewhere_position, inside_position, week_hour, week_instant};
    use googletest::prelude::*;

    #[gtest]
    fn the_week_opens_on_the_second_of_march() -> Result<()> {
        verify_that!(week_instant(0)?.to_string(), eq("2026-03-02T00:00:00Z"))
    }

    #[gtest]
    fn day_three_noon_is_the_fourth_of_march() -> Result<()> {
        verify_that!(week_hour(2 * 24 + 12)?.to_string(), eq("2026-03-04T12:00:00Z"))
    }

    #[gtest]
    fn a_week_holds_672_observations() {
        expect_that!(OBSERVATIONS_A_WEEK, eq(672));
    }

    #[gtest]
    fn the_inside_positions_run_from_one_corner_of_the_square_to_the_other() -> Result<()> {
        expect_that!(inside_position(0)?.to_string(), eq("[4.5005,52.5005]"));
        verify_that!(inside_position(SENSORS_INSIDE - 1)?.to_string(), eq("[4.5024,52.5024]"))
    }

    #[gtest]
    fn the_elsewhere_positions_lie_north_of_the_square() -> Result<()> {
        expect_that!(elsewhere_position(0)?.to_string(), eq("[4.6,52.6]"));
        verify_that!(elsewhere_position(SENSORS_ELSEWHERE - 1)?.to_string(), eq("[4.649,52.6]"))
    }
}
