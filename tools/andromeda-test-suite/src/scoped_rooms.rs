//! Rooms in Scopes set and removed at given hours, for a test whose subject is the Scope history of an answer made of
//! what several brokers hold (clauses 4.18, 5.7.3.4 and 5.7.4.4).

use crate::{
    broker::BrokerClient,
    outcome::Upserted,
    room_readings::{Reading, Room},
};
use googletest::prelude::*;
use ngsi_ld::model::{
    Input,
    OneOrMany,
    Output,
    Scope,
    evolution::{ScopeInstance, TemporalEntity},
};

/// One event of the Scope history of a Room, at an hour of 2026-11-06.
#[derive(Debug, Clone, Copy)]
pub enum ScopeEvent {
    /// The Room is in the Scope from the hour on.
    Set(&'static str, u32),
    /// The Room is in no Scope from the hour on.
    Removed(u32),
}

impl ScopeEvent {
    /// The instance a client writes for the event.
    fn instance(self) -> Result<ScopeInstance<Input>> {
        Ok(match self {
            ScopeEvent::Set(scope, hour) => ScopeInstance::new(OneOrMany::one(scope.parse::<Scope>()?)).with_observed_at(instant(hour).parse()?),
            ScopeEvent::Removed(hour) => ScopeInstance::removed(instant(hour).parse()?).with_observed_at(instant(hour).parse()?),
        })
    }

    /// The pair the `temporalValues` representation holds for the event.
    fn pair(self) -> Vec<String> {
        match self {
            ScopeEvent::Set(scope, hour) => vec![scope.to_owned(), instant(hour)],
            ScopeEvent::Removed(hour) => vec!["urn:ngsi-ld:null".to_owned(), instant(hour)],
        }
    }
}

/// The hour `hour` of 2026-11-06.
fn instant(hour: u32) -> String {
    format!("2026-11-06T{hour:02}:00:00Z")
}

/// The evolution of `room` with the Scope history `events` and `readings`.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn evolution_in_scopes(room: &Room, events: &[ScopeEvent], readings: &[Reading]) -> Result<TemporalEntity<Input>> {
    let mut evolution = room.evolution(readings)?;
    evolution.scope = events.iter().map(|event| event.instance()).collect::<Result<_>>()?;
    Ok(evolution)
}

/// The evolution of `room` with the Scope history `events` and a temperature at each hour of `hours`, whose value is the
/// hour.
///
/// # Errors
///
/// As for [`evolution_in_scopes`].
pub fn scoped_evolution(room: &Room, events: &[ScopeEvent], hours: &[u32]) -> Result<TemporalEntity<Input>> {
    let readings: Vec<Reading> = hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect();
    evolution_in_scopes(room, events, &readings)
}

/// Creates `room` at `broker` with what [`scoped_evolution`] gives it.
///
/// # Errors
///
/// Returns an error when the broker does not create it.
pub async fn hold_scoped(room: &Room, broker: &BrokerClient, events: &[ScopeEvent], hours: &[u32]) -> Result<()> {
    let evolution = scoped_evolution(room, events, hours)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    Ok(())
}

/// The pairs the `temporalValues` representation holds for the Scope history `events`.
#[must_use]
pub fn scope_pairs(events: &[ScopeEvent]) -> Vec<Vec<String>> {
    events.iter().map(|event| event.pair()).collect()
}

/// Requires `evolution` to hold the Scope history `events` and no other, each event with its hour.
///
/// # Errors
///
/// Returns the error of an event that cannot be written.
pub fn expect_scopes(evolution: &TemporalEntity<Output>, events: &[ScopeEvent]) -> Result<()> {
    let expected = events.iter().map(|event| event.instance()).collect::<Result<Vec<_>>>()?;
    let expected: Vec<_> = expected.iter().map(|event| (event.value(), event.observed_at())).collect();
    let held: Vec<_> = evolution.scope.iter().map(|event| (event.value(), event.observed_at())).collect();
    expect_that!(held, eq(&expected), "the Scopes of {}", evolution.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        namespace::Namespace,
        room_readings::Room,
        scoped_rooms::{
            ScopeEvent::{Removed, Set},
            scope_pairs,
            scoped_evolution,
        },
    };
    use googletest::prelude::*;

    #[gtest]
    fn a_scoped_room_holds_each_event_and_a_temperature_for_each_hour() -> Result<()> {
        let events = [Set("/a", 6), Removed(7)];
        let evolution = scoped_evolution(&Room::of(&Namespace::fresh(), 1)?, &events, &[8, 9])?;
        expect_that!(evolution.scope.len(), eq(2));
        expect_that!(evolution.attributes.len(), eq(1));
        let expected = [["/a", "2026-11-06T06:00:00Z"], ["urn:ngsi-ld:null", "2026-11-06T07:00:00Z"]];
        verify_that!(scope_pairs(&events), eq(&expected))
    }
}
