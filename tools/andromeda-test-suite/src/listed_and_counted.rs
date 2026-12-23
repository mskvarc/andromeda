//! The temperatures of a Room an answer lists beside the number of them the same request aggregates, for a test whose
//! subject is that the two are of the same instances (clauses 5.7.3.4 and 5.7.4.4).

use crate::{broker::BrokerClient, raw_temporal, room_readings::Room};
use bytes::Bytes;
use googletest::prelude::*;
use http::{Response, StatusCode};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};

/// The one Attribute read.
const ATTRIBUTE: &str = "temperature";

/// How the temperatures of a Room are asked for.
#[derive(Clone, Copy, Debug)]
enum Reading {
    /// Retrieve Temporal Evolution.
    Retrieval,
    /// Query Temporal Evolution of Entities by its type and identifier.
    Query,
}

/// The Room `answer` holds, `None` in an answer without one.
fn room_of(answer: &Response<Bytes>) -> Result<Option<Value>> {
    let document: Value = sonic_rs::from_slice(answer.body())?;
    Ok(match document.as_array() {
        Some(rooms) => rooms.first().cloned(),
        None => Some(document),
    })
}

/// The member `member` of the temperature of `room` in each dataset, one after the other.
fn of_every_dataset(room: &Value, member: &str) -> Vec<Value> {
    let Some(temperature) = room.get(ATTRIBUTE) else {
        return Vec::new();
    };
    let datasets = temperature
        .as_array()
        .map_or_else(|| vec![temperature.clone()], |datasets| datasets.iter().cloned().collect());
    let entries = |dataset: &Value| {
        dataset
            .get(member)
            .and_then(|entries| entries.as_array().map(|entries| entries.iter().cloned().collect::<Vec<_>>()))
    };
    datasets.iter().filter_map(entries).flatten().collect()
}

/// The first element of each of `entries`, in ascending order.
fn numbers(entries: &[Value]) -> Vec<i64> {
    let mut numbers: Vec<i64> = entries.iter().filter_map(|entry| entry.get(0).and_then(Value::as_i64)).collect();
    numbers.sort_unstable();
    numbers
}

/// Asks for `room` at `broker` as `reading` says, with `parameters`, and requires 200 OK.
async fn read(broker: &BrokerClient, room: &Room, reading: Reading, parameters: &[(&str, &str)]) -> Result<Option<Value>> {
    let id = room.id.to_string();
    let answer = match reading {
        Reading::Retrieval => raw_temporal::retrieve(broker, &room.id, parameters).await?,
        Reading::Query => raw_temporal::query(broker, &[&[("type", room.entity_type.as_str()), ("id", id.as_str())], parameters].concat()).await?,
    };
    verify_that!(answer.status(), eq(StatusCode::OK))?;
    room_of(&answer)
}

/// Requires each of `readings` of `room` with `parameters` to count as many temperatures as `aggregatedValues` as it lists
/// as `temporalValues`, and the greatest of both to be one; answers the temperatures listed by the first.
async fn compared(broker: &BrokerClient, room: &Room, readings: &[Reading], parameters: &[(&str, &str)]) -> Result<Vec<i64>> {
    let mut first = None;
    for reading in readings {
        let asking = |format: &[(&'static str, &'static str)]| [parameters, format].concat();
        let listing = read(broker, room, *reading, &asking(&[("format", "temporalValues")])).await?;
        let counting = asking(&[("format", "aggregatedValues"), ("aggrMethods", "max,totalCount")]);
        let aggregates = read(broker, room, *reading, &counting).await?;
        let of = |room: &Option<Value>, member| room.as_ref().map_or_default(|room| of_every_dataset(room, member));
        let listed = numbers(&of(&listing, "values"));
        let counted: i64 = numbers(&of(&aggregates, "totalCount")).iter().sum();
        expect_that!(counted, eq(i64::try_from(listed.len())?), "{reading:?} {parameters:?} listing {listed:?}");
        expect_that!(numbers(&of(&aggregates, "max")).last(), eq(listed.last()), "{reading:?} {parameters:?}");
        first.get_or_insert(listed);
    }
    Ok(first.unwrap_or_default())
}

/// Requires Retrieve and Query of `room` at `broker` with `parameters` to count as many temperatures as they list, and to
/// have the greatest listed for their `max`; answers the temperatures listed, in ascending order.
///
/// # Errors
///
/// Returns the error of a request that cannot be written or sent, and a failure for an answer other than 200 OK.
pub async fn listed_and_counted(broker: &BrokerClient, room: &Room, parameters: &[(&str, &str)]) -> Result<Vec<i64>> {
    compared(broker, room, &[Reading::Retrieval, Reading::Query], parameters).await
}

/// The same of Query alone, for the parameters a retrieval has none of.
///
/// # Errors
///
/// As for [`listed_and_counted`].
pub async fn queried_and_counted(broker: &BrokerClient, room: &Room, parameters: &[(&str, &str)]) -> Result<Vec<i64>> {
    compared(broker, room, &[Reading::Query], parameters).await
}

#[cfg(test)]
mod tests {
    use crate::listed_and_counted::{numbers, of_every_dataset, room_of};
    use bytes::Bytes;
    use googletest::prelude::*;
    use http::Response;

    #[gtest]
    fn the_temperatures_of_every_dataset_are_read_of_an_entity_and_of_a_list() -> Result<()> {
        let datasets = r#"{"temperature": [{"values": [[3, "b"], [1, "a"]]}, {"datasetId": "urn:ngsi-ld:Dataset:a", "values": [[2, "a"]]}]}"#;
        let single = r#"{"temperature": {"values": [[4, "a"]]}}"#;
        for (body, listed) in [
            (datasets.to_owned(), vec![1, 2, 3]),
            (format!("[{single}]"), vec![4]),
            (String::from("{}"), Vec::new()),
        ] {
            let room = room_of(&Response::new(Bytes::from(body)))?.or_fail()?;
            expect_that!(numbers(&of_every_dataset(&room, "values")), eq(&listed));
        }
        expect_that!(room_of(&Response::new(Bytes::from_static(b"[]")))?.is_none(), eq(true));
        Ok(())
    }
}
