//! A history of several pages that meets a filter on the first of them and holds instances that do not on the last, for a
//! test whose subject is that a filter selects an Entity once for all of them (clause 5.7.4.4).

use crate::room_readings::Room;
use googletest::prelude::*;
use ngsi_ld::model::{
    DateTime,
    GeoProperty,
    Input,
    Property,
    Scope,
    evolution::{ScopeInstance, TemporalEntity},
    geometry::{Position, Shape},
};

/// How many instances of `other` a history holds: more than four pages of the default size.
pub const OTHERS: i64 = 450;

/// Whether a history holds the Attribute no filter names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Others {
    /// It holds [`OTHERS`] of it.
    Held,
    /// It holds none.
    Absent,
}

/// The instant `minutes` after midnight of 2026-11-06.
fn at(minutes: u32) -> Result<DateTime> {
    Ok(format!("2026-11-06T{:02}:{:02}:00Z", minutes / 60, minutes % 60).parse()?)
}

/// `room` with the levels 9 at 08:00, 1 at 08:30, 8 at 11:00 and 2 at 21:00, the Scope /a from 07:00 and /b from 08:30
/// on, the location (9, 0) at 08:00 and (50, 50) at 22:00, and one `other` a minute from 09:00 on where `others` says so.
///
/// # Errors
///
/// Returns the error of a member that is not valid.
pub fn evolution(room: &Room, others: Others) -> Result<TemporalEntity<Input>> {
    let mut evolution = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
    for (level, minutes) in [(9, 480), (1, 510), (8, 660), (2, 1_260)] {
        evolution = evolution.property("level", Property::builder(level).observed_at(at(minutes)?));
    }
    let others = match others {
        Others::Held => 540..990,
        Others::Absent => 0..0,
    };
    for minutes in others {
        evolution = evolution.property("other", Property::builder(0).observed_at(at(minutes)?));
    }
    for (coordinates, minutes) in [((9.0, 0.0), 480), ((50.0, 50.0), 1_320)] {
        let place = Shape::Point(Position::try_new(coordinates.0, coordinates.1)?);
        evolution = evolution.geo_property("location", GeoProperty::builder(place).observed_at(at(minutes)?));
    }
    for (scope, minutes) in [("/a", 420), ("/b", 510)] {
        evolution = evolution.scope(ScopeInstance::new(scope.parse::<Scope>()?).with_observed_at(at(minutes)?));
    }
    Ok(evolution.build()?)
}

#[cfg(test)]
mod tests {
    use crate::{
        filtered_history::{OTHERS, Others, evolution},
        namespace::Namespace,
        room_readings::Room,
    };
    use googletest::prelude::*;

    #[gtest]
    fn a_history_holds_as_many_others_as_it_says() -> Result<()> {
        let history = evolution(&Room::of(&Namespace::fresh(), 1)?, Others::Held)?;
        expect_that!(history.attributes.len(), eq(3));
        expect_that!(OTHERS, eq(990 - 540));
        Ok(())
    }
}
