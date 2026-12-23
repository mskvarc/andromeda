//! The Scope events the Context Sources answered of one Entity, each at its
//! place on the axis of a query (clause 4.18).
//!
//! A grouped aggregate is keyed by the Scope in force at each instant, whichever
//! part of the Entity states it, so every event of every answer counts: those of
//! the parts it is aggregated over, and those asked for to key it alone. The
//! place of an event is the one the merge of the parts gives it, a removal
//! without an instant on the axis standing at the instant it was deleted. The
//! instant it was observed at stands beside it, which tells apart the events a
//! request gave one `createdAt`.
//!
//! A holder asked on `createdAt` may answer the events of one request as one, in
//! the Scopes of all of them or, where one is a removal, as that alone.

use crate::{error::TemporalError, merged_instances::AnsweredInstances, reified_scope::value_observations, scope_observation::ScopeObservation};
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_lexicon::{scope::path::ScopePath, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, scope_history::scope_instant};
use chrono::{DateTime, Utc};

/// One event of the Scope history of an Entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedScope {
    /// The instant it stands at.
    pub at: DateTime<Utc>,
    /// The instant it was observed at, that of its deletion for a removal which
    /// states none; `None` for an event without one.
    pub observed_at: Option<DateTime<Utc>>,
    /// The Scopes the Entity is in from then on; none where its Scope was
    /// removed.
    pub scopes: Vec<ScopePath>,
}

/// What the answers state of the Scope of one Entity.
#[derive(Debug, Default)]
pub struct AnsweredScope {
    /// The events, in the order they came.
    pub events: Vec<PlacedScope>,
    /// Why the first event left out for naming no Scope clause 4.18 admits is
    /// none; `None` when every one reads.
    pub refusal: Option<TemporalError>,
}

/// Whether an event of the Scope history `answer` holds may stand for several that
/// its holder put together for sharing an instant: one in several Scopes, or a
/// removal.
#[must_use]
pub fn may_be_put_together(answer: &TemporalDocument) -> bool {
    let events = answer.instances().filter(|(name, _)| name.is_scope());
    events
        .filter_map(|(_, event)| value_observations(event.value()).ok())
        .any(|observations| observations.len() > 1 || observations.contains(&ScopeObservation::Deleted))
}

impl AnsweredInstances {
    /// The Scope events answered of the Entity, placed on `timeproperty`. One
    /// with no place there is in force at no instant of it.
    #[must_use]
    pub fn scope_on(&self, timeproperty: TimeProp) -> AnsweredScope {
        let mut answered = AnsweredScope::default();
        for (event, at) in self.scope_events().filter_map(|event| Some((event, scope_instant(event, timeproperty)?))) {
            match value_observations(event.value()) {
                Ok(observations) => answered.events.push(PlacedScope {
                    at,
                    observed_at: scope_instant(event, TimeProp::Observed),
                    scopes: observations
                        .into_iter()
                        .filter_map(|observation| match observation {
                            ScopeObservation::Path(path) => Some(path),
                            ScopeObservation::Deleted => None,
                        })
                        .collect(),
                }),
                Err(refusal) => answered.refusal = answered.refusal.or_else(|| Some(EntityRefusal::Scope(refusal).into())),
            }
        }
        answered
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        answered_scope::{AnsweredScope, PlacedScope, may_be_put_together},
        merged_instances::AnsweredInstances,
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_query::{
        projection::{expanded_projection::ExpandedProjection, returned_attributes::ReturnedAttributes},
        temporal::window::{TemporalWindow, TimeInterval},
    };
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    fn at(hour: u32) -> DateTime<Utc> {
        spelled(hour).parse().expect("an instant")
    }

    fn spelled(hour: u32) -> String {
        format!("2026-11-06T{hour:02}:00:00Z")
    }

    /// The Scope `value` observed at `hour`.
    fn event(value: &Value, hour: u32) -> Value {
        json!({"type": "Property", "value": value, "observedAt": spelled(hour)})
    }

    /// The Scope read on `timeproperty` of one answer aggregated over a window
    /// from 07:00 to 12:00 and one keying its groups, holding the events given.
    async fn scope_of(timeproperty: TimeProp, aggregated: Value, keys: Value) -> AnsweredScope {
        let part = |scope: Value| json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": scope});
        let window = TemporalWindow::builder()
            .timeproperty(timeproperty)
            .interval(TimeInterval::Between { from: at(7), to: at(12) })
            .build();
        AnsweredInstances::within(
            vec![answered(&part(aggregated)).await],
            vec![answered(&part(keys)).await],
            window,
            &ReturnedAttributes::of(&ExpandedProjection::default(), &[]),
        )
        .scope_on(timeproperty)
    }

    fn placed(hour: u32, scopes: &[&str]) -> PlacedScope {
        PlacedScope {
            at: at(hour),
            observed_at: Some(at(hour)),
            scopes: scopes.iter().map(|scope| scope.parse().expect("a Scope")).collect(),
        }
    }

    /// Clause 4.18: the Scope in force when the window opens was set before it,
    /// and one set once it has closed is in force at none of its instants.
    #[tokio::test]
    async fn every_event_before_the_window_ends_counts_whichever_answer_holds_it() {
        let scope = scope_of(
            TimeProp::Observed,
            json!([event(&json!(["/a", "/b"]), 8)]),
            json!([event(&json!("/c"), 6), event(&json!("/d"), 13)]),
        )
        .await;
        assert_eq!(scope.events, vec![placed(8, &["/a", "/b"]), placed(6, &["/c"])]);
        assert!(scope.refusal.is_none(), "{:?}", scope.refusal);
    }

    /// Clause 4.5.7: a removal is answered with `deletedAt` and no `observedAt`.
    #[tokio::test]
    async fn a_removal_stands_at_the_instant_it_was_deleted() {
        let removal = json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": spelled(9)});
        let scope = scope_of(TimeProp::Observed, json!([removal]), json!([event(&json!("/c"), 6)])).await;
        assert_eq!(scope.events, vec![placed(9, &[]), placed(6, &["/c"])]);
    }

    #[tokio::test]
    async fn an_event_without_an_instant_on_the_axis_is_in_force_nowhere() {
        let scope = scope_of(TimeProp::Modified, json!([event(&json!("/a"), 8)]), json!([event(&json!("/c"), 6)])).await;
        assert_eq!(scope.events, vec![]);
    }

    /// Clause 4.18 grammar: `-` is no character of a level, so `/a-b` is no
    /// Scope, and the others still stand.
    #[tokio::test]
    async fn an_event_naming_no_scope_is_left_out_with_its_refusal() {
        let scope = scope_of(TimeProp::Observed, json!([event(&json!("/a-b"), 8)]), json!([event(&json!("/c"), 6)])).await;
        assert_eq!(scope.events, vec![placed(6, &["/c"])]);
        assert!(scope.refusal.is_some());
    }

    /// Clause 4.18 merges the values of an Entity at one instant, so an event in
    /// one Scope is one event, and any other may be several.
    #[tokio::test]
    async fn an_event_in_one_scope_stands_for_no_other() {
        let removal = json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": spelled(9)});
        for (events, put_together) in [
            (json!([event(&json!("/a"), 6), event(&json!("/b"), 8)]), false),
            (json!([event(&json!("/a"), 6), event(&json!(["/a", "/b"]), 8)]), true),
            (json!([event(&json!("/a"), 6), removal]), true),
        ] {
            let answer = answered(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": events})).await;
            assert_eq!(may_be_put_together(&answer), put_together, "{events}");
        }
    }
}
