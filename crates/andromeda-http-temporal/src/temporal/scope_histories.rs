//! The Scope histories the context sources hold of the entities a grouped read
//! aggregates (temporal aggregation grouping extension).
//!
//! No parameter of clause 5.7.4 asks for the Scope alone, so its history comes
//! beside an instance of each Attribute the source holds. Those answer nothing
//! that was asked, and an entity a source states no Scope of is keyed by nothing
//! it holds.
//!
//! The sources are asked once. The few entities with an event that may stand for
//! several are asked for again on the property that tells those apart, whose
//! answer stands in place of the first for each source and entity that gives one.

use crate::temporal::{ProblemResponse, TemporalQueryParameters};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_request::query::temporal::group_keys::ScopeDating;
use andromeda_temporal::answered_scope::may_be_put_together;
use futures::future::BoxFuture;
use std::collections::HashSet;

/// The Scope history each source holds of `entities`, which the query of `params`
/// matched; none where no Scope can be in force on its Temporal Property. `ask`
/// forwards one query to the sources.
///
/// # Errors
///
/// The failures of `ask`.
pub(super) async fn gather_scope_histories<'f>(
    params: &TemporalQueryParameters,
    entities: &HashSet<Identifier>,
    ask: impl Fn(TemporalQueryParameters) -> BoxFuture<'f, Result<Vec<ForwardedTemporalEntities>, ProblemResponse>>,
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    // clone: each query owns the identifiers it names
    let Some(by_creation) = params.scope_history(ScopeDating::Creation, entities.iter().cloned().collect()) else {
        return Ok(Vec::new());
    };
    let histories = scope_histories(ask(by_creation).await?);
    let unclear: HashSet<&Identifier> = histories
        .iter()
        .flat_map(|source| &source.entities)
        .filter_map(TemporalHistory::instances)
        .filter(|document| may_be_put_together(document))
        .filter_map(|document| document.id())
        .filter(|entity_id| entities.contains(*entity_id))
        .collect();
    if unclear.is_empty() {
        return Ok(histories);
    }
    let Some(by_observation) = params.scope_history(ScopeDating::Observation, unclear.into_iter().cloned().collect()) else {
        return Ok(histories);
    };
    let told_apart = scope_histories(ask(by_observation).await?);
    Ok(with_events_told_apart(histories, told_apart))
}

/// `histories`, with those `told_apart` holds of the same source and entity in
/// their place. An event without an `observedAt`, as a removal its source dates by
/// `deletedAt` alone, is in the first only.
fn with_events_told_apart(mut histories: Vec<ForwardedTemporalEntities>, told_apart: Vec<ForwardedTemporalEntities>) -> Vec<ForwardedTemporalEntities> {
    let answered: HashSet<(Option<&Identifier>, &Identifier)> = told_apart
        .iter()
        .flat_map(|source| {
            source
                .entities
                .iter()
                .filter_map(|entity| Some((source.registration_id.as_ref(), entity.id()?)))
        })
        .collect();
    for source in &mut histories {
        let registration = source.registration_id.as_ref();
        source.entities.retain_mut(|entity| match entity {
            TemporalHistory::Instances(document) if document.id().is_some_and(|id| answered.contains(&(registration, id))) => {
                document.narrow_instances(|_, event| event.instant_on(TimeProp::Observed).is_none());
                document.instances().next().is_some()
            }
            TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => true,
        });
    }
    histories.extend(told_apart);
    histories
}

/// `sources` with the Scope history of each entity alone, less the entities
/// without one.
fn scope_histories(mut sources: Vec<ForwardedTemporalEntities>) -> Vec<ForwardedTemporalEntities> {
    for source in &mut sources {
        source.entities.retain_mut(|entity| match entity {
            TemporalHistory::Instances(document) => {
                document.retain_attributes(AttributeName::is_scope);
                document.instances().next().is_some()
            }
            TemporalHistory::Aggregates(_) => false,
        });
    }
    sources
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{TemporalQueryParameters, scope_histories::gather_scope_histories},
        test_history::held_history,
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::rendering::instant_text, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_temporal::key_placement::placed_on;
    use futures::FutureExt;
    use sonic_rs::{Value, json};
    use std::{collections::HashSet, sync::Mutex};

    fn at(hour: u32) -> String {
        format!("2026-11-06T{hour:02}:00:00Z")
    }

    fn van(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Van:{number}").parse().expect("a valid identifier")
    }

    /// What the registration `name` answers: the van `number` with a speed, and
    /// `scope` where it has one.
    async fn answered(name: &str, number: u32, scope: Option<Value>) -> ForwardedTemporalEntities {
        let mut entity = json!({
            "id": van(number).to_string(),
            "type": "Van",
            "speed": [{"type": "Property", "value": 1, "observedAt": at(8), "createdAt": at(20)}]
        });
        if let Some(scope) = scope {
            entity["scope"] = scope;
        }
        ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities: vec![held_history(entity).await],
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// The Scope `value` observed at the hour `observed`, if at any, and created at
    /// 20:00.
    fn event(value: &Value, observed: Option<u32>) -> Value {
        let mut event = json!({"type": "Property", "value": value, "createdAt": at(20)});
        if let Some(hour) = observed {
            event["observedAt"] = json!(at(hour));
        }
        event
    }

    /// The instant each event kept is placed at on `observedAt`, by its source and its
    /// entity, and the Temporal Property and the entities of each query sent, where
    /// the sources answer the queries with `answers` in turn.
    async fn gathered(answers: Vec<Vec<ForwardedTemporalEntities>>) -> (Vec<(String, String, Vec<Option<String>>)>, Vec<(TimeProp, Vec<Identifier>)>) {
        let params: TemporalQueryParameters =
            serde_urlencoded::from_str("type=Van&timerel=after&timeAt=2026-11-06T07:00:00Z&format=groupedValues&aggrGroupBy=scope")
                .expect("a valid temporal query");
        let (answers, asked) = (Mutex::new(answers.into_iter()), Mutex::new(Vec::new()));
        let ask = |query: TemporalQueryParameters| {
            let axis = query.timeproperty_or_default();
            asked.lock().expect("one query at a time").push((axis, query.id.unwrap_or_default()));
            let answer = answers.lock().expect("one query at a time").next().expect("no more queries are sent");
            async move { Ok(answer) }.boxed()
        };
        let Ok(histories) = gather_scope_histories(&params, &HashSet::from([van(1), van(2)]), ask).await else {
            panic!("the sources answer");
        };
        let kept = histories
            .iter()
            .flat_map(|source| source.entities.iter().map(move |entity| (source, entity)))
            .filter_map(|(source, entity)| {
                let TemporalHistory::Instances(document) = entity else {
                    return None;
                };
                assert!(document.instances().all(|(name, _)| name.is_scope()));
                let events = document.instances().map(|(_, event)| placed_on(event, TimeProp::Observed).map(instant_text));
                Some((source.registration_id.as_ref()?.to_string(), document.id()?.to_string(), events.collect()))
            })
            .map(|(registration, entity, events)| {
                let last = |id: String| id.rsplit(':').next().map_or_default(ToOwned::to_owned);
                (last(registration), last(entity), events)
            })
            .collect();
        (kept, asked.into_inner().expect("every query is sent"))
    }

    /// One request is all it takes where every event is in one Scope. An entity
    /// whose source states no Scope would be aggregated again for nothing.
    #[tokio::test]
    async fn a_history_of_single_scopes_is_asked_for_once() {
        let scope = json!([event(&json!("/a"), Some(6)), event(&json!("/b"), Some(10))]);
        let (kept, asked) = gathered(vec![vec![answered("b", 1, Some(scope)).await, answered("c", 2, None).await]]).await;
        pretty_assertions::assert_eq!(kept, vec![("b".to_owned(), "1".to_owned(), vec![Some(at(6)), Some(at(10))])]);
        let [(TimeProp::Created, entities)] = asked.as_slice() else {
            panic!("one query on createdAt: {asked:?}");
        };
        pretty_assertions::assert_eq!(entities.iter().collect::<HashSet<_>>(), HashSet::from([&van(1), &van(2)]));
    }

    /// The events of one request come as one on the instant they share, and one by
    /// one on `observedAt`. Those stand for the entity of the source that told them
    /// apart, beside the event that carries no `observedAt`.
    #[tokio::test]
    async fn an_event_in_several_scopes_is_asked_for_again_on_observed_at() {
        let together = json!([event(&json!(["/a", "/b"]), Some(6)), event(&json!("/c"), None)]);
        let apart = json!([event(&json!("/a"), Some(6)), event(&json!("/b"), Some(10))]);
        let first = vec![
            answered("b", 1, Some(together)).await,
            answered("c", 1, Some(json!([event(&json!("/d"), Some(7))]))).await,
            answered("c", 2, Some(json!([event(&json!("/e"), Some(8))]))).await,
        ];
        let (kept, asked) = gathered(vec![first, vec![answered("b", 1, Some(apart)).await]]).await;
        pretty_assertions::assert_eq!(
            kept,
            vec![
                ("b".to_owned(), "1".to_owned(), vec![None]),
                ("c".to_owned(), "1".to_owned(), vec![Some(at(7))]),
                ("c".to_owned(), "2".to_owned(), vec![Some(at(8))]),
                ("b".to_owned(), "1".to_owned(), vec![Some(at(6)), Some(at(10))]),
            ]
        );
        let [_, (TimeProp::Observed, entities)] = asked.as_slice() else {
            panic!("a second query on observedAt: {asked:?}");
        };
        pretty_assertions::assert_eq!(entities, &[van(1)]);
    }

    /// Clause 4.5.7 dates a removal by `deletedAt`, and a source that gives it no
    /// `observedAt` can't answer it on that property.
    #[tokio::test]
    async fn a_removal_without_an_observed_at_stands_beside_the_events_told_apart() {
        let removal = json!({"type": "Property", "value": "urn:ngsi-ld:null", "createdAt": at(20), "deletedAt": at(9)});
        let together = json!([event(&json!(["/a", "/b"]), Some(6)), removal]);
        let apart = json!([event(&json!("/a"), Some(6)), event(&json!("/b"), Some(7))]);
        let (kept, _asked) = gathered(vec![vec![answered("b", 1, Some(together)).await], vec![answered("b", 1, Some(apart)).await]]).await;
        pretty_assertions::assert_eq!(
            kept,
            vec![
                ("b".to_owned(), "1".to_owned(), vec![Some(at(9))]),
                ("b".to_owned(), "1".to_owned(), vec![Some(at(6)), Some(at(7))]),
            ]
        );
    }
}
