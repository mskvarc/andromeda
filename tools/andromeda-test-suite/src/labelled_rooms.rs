//! Rooms with one `label`, a `LanguageProperty` whose English text changes while its Dutch one stays, held at different
//! brokers, for a test whose subject is that a language filter reads alike whichever broker holds the Entity (clauses
//! 4.15, 5.7.1.5 and 5.7.2.5).

use crate::{
    broker::BrokerClient,
    outcome::Upserted,
    raw_call::{call, target},
    room_readings::Room,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::{LanguageMap, LanguageProperty, evolution::TemporalEntity};
use sonic_rs::Value;

/// The hour of 2026-11-06 each label of a Room is observed at, with its English and its Dutch text.
pub const LABELS: [(&str, &str, &str); 2] = [("08", "north", "noord"), ("09", "south", "noord")];

/// Creates the evolution of `room` at `broker` with the two [`LABELS`].
///
/// # Errors
///
/// Returns an error when the broker does not create it.
pub async fn hold_labels(broker: &BrokerClient, room: &Room) -> Result<()> {
    let mut evolution = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
    for (hour, english, dutch) in LABELS {
        let label =
            LanguageProperty::builder(LanguageMap::try_from_pairs([("en", english), ("nl", dutch)])?).observed_at(format!("2026-11-06T{hour}:00:00Z").parse()?);
        evolution = evolution.language_property("label", label);
    }
    broker.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
    Ok(())
}

/// Retrieves each of `rooms`, and queries it by its type and identifier, at `broker` with `parameters` and `headers`, and
/// requires every answer to be 200 OK. Returns what each operation answered for each of them in turn, its identifier left
/// out: the retrievals, then the queries.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or read, and a failure when one is not answered 200 OK.
pub async fn read_alike(broker: &BrokerClient, rooms: [&Room; 2], parameters: &[(&str, &str)], headers: &[(&str, &str)]) -> Result<[[Value; 2]; 2]> {
    let mut retrieved = Vec::new();
    let mut queried = Vec::new();
    let headers = [&[("Accept", "application/json")], headers].concat();
    for room in rooms {
        let id = room.id.to_string();
        let selecting = [&[("type", room.entity_type.as_str()), ("id", id.as_str())], parameters].concat();
        for (path, answers) in [
            (target(&format!("temporal/entities/{id}"), parameters), &mut retrieved),
            (target("temporal/entities", &selecting), &mut queried),
        ] {
            let answer = call(broker, Method::GET, &path, &headers, None).await?;
            verify_that!(answer.status(), eq(StatusCode::OK))?;
            let unnamed = String::from_utf8(answer.body().to_vec())?.replace(&id, "");
            answers.push(sonic_rs::from_str::<Value>(&unnamed)?);
        }
    }
    let pair = |answers: Vec<Value>| <[Value; 2]>::try_from(answers).ok().or_fail();
    Ok([pair(retrieved)?, pair(queried)?])
}
