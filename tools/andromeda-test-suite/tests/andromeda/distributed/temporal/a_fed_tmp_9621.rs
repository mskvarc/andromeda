//! A language filter changes no group of an Entity whose key a source holds.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_count, json_equals},
    broker,
    cleanup::Cleanup,
    forwarded_query::query_values,
    namespace::Namespace,
    raw_call::{call, target},
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
    zoned_rooms::{SPEEDS, hold, source},
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};

/// The path a source registered under the prefix `a` answers Query Temporal Evolution of Entities at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The `label` a Room carries from 08:00, in English and in Dutch.
const LABEL: &str = r#""label": [{"type": "LanguageProperty", "languageMap": {"en": "north", "nl": "noord"}, "observedAt": "2026-11-06T08:00:00Z"}]"#;

/// Pins: over a Room whose speeds 10, 20 and 30 and whose label from 08:00, north in English and noord in Dutch, the broker
/// holds, and one whose label a source alone holds, Retrieve and Query as `groupedValues` avg by label[en] answer both Rooms
/// alike with lang=nl, with Accept-Language nl and without either: 10 under `@none` and 25 under north, with attrs=speed, with
/// omit=label, with splitEntities=true and with none of them. By label they answer 400 `BadRequestData` naming the key for
/// both, and no request to the source carries a lang
/// Clause: 4.15, 4.9, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them, and `accept_language` reads
/// Accept-Language as the language filter. A filter chooses the language an answer is written in, and the value in effect
/// belongs to the Entity
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9621_a_language_filter_changes_no_group_of_a_key_a_source_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let (here, there) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    hold(&broker, &here, &format!("{SPEEDS}, {LABEL}")).await?;
    hold(&broker, &there, SPEEDS).await?;
    let held = format!(r#"{{"id": "{}", "type": "{}", {LABEL}}}"#, there.id, there.entity_type);
    let json = |body: &str| source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), body);
    let retrieval = format!("{SOURCE_PATH}/{}", there.id);
    // The source holds the label alone, so it answers a request naming another Attribute as one it holds nothing for.
    for naming_the_label in [true, false] {
        let asking = |path: &str| {
            let asked = SourceRequest::new(Method::GET, path).query("timerel", "after");
            if naming_the_label {
                asked.query_containing("attrs", "label")
            } else {
                asked.without_query("attrs")
            }
        };
        source.answer_when(asking(&retrieval), json(&held)).await?;
        source
            .answer_when(asking(SOURCE_PATH).query_containing("id", &there.id), json(&format!("[{held}]")))
            .await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let read = async |room: &Room, asked: &[(&str, &str)], headers: &[(&str, &str)]| -> Result<_> {
        let id = room.id.to_string();
        let grouped = [("format", "groupedValues"), ("aggrMethods", "avg")];
        let asked = [WINDOW.as_slice(), &grouped, asked].concat();
        let selecting = [&[("type", room.entity_type.as_str()), ("id", id.as_str())], asked.as_slice()].concat();
        let headers = [&[("Accept", "application/json")], headers].concat();
        // Retrieve Temporal Evolution takes no `splitEntities` (Table 6.19.3.1-1).
        let retrieved: Vec<(&str, &str)> = asked.into_iter().filter(|(name, _)| *name != "splitEntities").collect();
        let retrieval = target(&format!("temporal/entities/{id}"), &retrieved);
        Ok([
            (call(&broker, Method::GET, &retrieval, &headers, None).await?, "$"),
            (
                call(&broker, Method::GET, &target("temporal/entities", &selecting), &headers, None).await?,
                "$[0]",
            ),
        ])
    };
    let dutch = [("Accept-Language", "nl")];
    for (lang, headers) in [(None, [].as_slice()), (Some(("lang", "nl")), &[]), (None, &dutch)] {
        for narrowing in [None, Some(("attrs", "speed")), Some(("omit", "label")), Some(("splitEntities", "true"))] {
            let asked: Vec<(&str, &str)> = [Some(("aggrGroupBy", "label[en]")), lang, narrowing].into_iter().flatten().collect();
            for room in [&here, &there] {
                for (answer, answered) in read(room, &asked, headers).await? {
                    let groups = format!("{answered}.speed.avg");
                    let context = format!("{} at {answered}: {asked:?} {headers:?}", room.id);
                    expect_that!(answer.status(), eq(StatusCode::OK), "{context}");
                    expect_that!(answer.body(), json_count(&groups, 2), "{context}");
                    expect_that!(answer.body(), json_equals(&format!("{groups}['@none'][0][0]"), 10), "{context}");
                    expect_that!(answer.body(), json_equals(&format!("{groups}.north[0][0]"), 25), "{context}");
                }
            }
        }
        let whole: Vec<(&str, &str)> = [Some(("aggrGroupBy", "label")), lang].into_iter().flatten().collect();
        for room in [&here, &there] {
            for (answer, answered) in read(room, &whole, headers).await? {
                let context = format!("{} at {answered}: {whole:?} {headers:?}", room.id);
                expect_that!(answer.status(), eq(StatusCode::BAD_REQUEST), "{context}");
                expect_that!(answer.body(), json_contains_text("$.detail", "'label'"), "{context}");
            }
        }
    }
    for path in [SOURCE_PATH, &retrieval] {
        let forwarded = source.received_on(Method::GET, path).await?;
        expect_that!(forwarded, not(is_empty()), "{path}");
        for request in &forwarded {
            expect_that!(query_values(request, "lang"), is_empty(), "{path}");
        }
    }
    Ok(())
}
