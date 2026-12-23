//! Where the instances that key the groups of an aggregate stand, and which of
//! them say what is in effect in a window (temporal aggregation grouping
//! extension).
//!
//! A deletion ends the value of its dataset as the removal of a Scope ends the
//! Scope, so it is placed where such a removal is: at its instant on the Temporal
//! Property of the window, or at the instant it was deleted where it carries none.
//! What is in effect in the window was set inside it or by the latest instance
//! placed by the time it opens, one for each dataset. Every earlier instance has
//! ended by then.

use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, scope_history::scope_instant};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// Where `instance` stands on `timeproperty` for the groups it keys; `None` where
/// it has no place there.
#[must_use]
pub fn placed_on(instance: &InstanceDocument, timeproperty: TimeProp) -> Option<DateTime<Utc>> {
    scope_instant(instance, timeproperty)
}

/// Keep of the evolution `part` what is in effect at an instant of `window`: the
/// instances and Scope events placed inside it, and the latest of each dataset and
/// of the Scope placed by the time it opens.
pub(crate) fn retain_in_effect(part: &mut TemporalDocument, window: TemporalWindow) {
    part.retain_valid_scope(window);
    let placed = |instance: &InstanceDocument| placed_on(instance, window.timeproperty);
    let mut in_force: HashMap<(AttributeName, Option<Identifier>), DateTime<Utc>> = HashMap::new();
    if let Some(opening) = window.interval.opening() {
        for (name, instance) in part.axis_instances() {
            if let Some(at) = placed(instance).filter(|at| at <= opening) {
                // clone: the evolution loses instances while the latest ones are looked up
                let latest = in_force.entry((name.clone(), instance.dataset_id().cloned())).or_insert(at);
                *latest = (*latest).max(at);
            }
        }
    }
    let in_force = in_force;
    part.narrow_instances(|name, instance| {
        name.is_scope()
            || placed(instance).is_some_and(|at| {
                window.interval.holds(at)
                    || in_force
                        .get(&(name.clone(), instance.dataset_id().cloned()))
                        .is_some_and(|latest| *latest == at)
            })
    });
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        key_placement::{placed_on, retain_in_effect},
    };
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    fn spelled(hour: u32) -> String {
        format!("2026-11-06T{hour:02}:00:00Z")
    }

    fn at(hour: u32) -> DateTime<Utc> {
        spelled(hour).parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn brand(value: &str, hour: u32, dataset: Option<&str>) -> Value {
        let mut brand = json!({"type": "Property", "value": value, "observedAt": spelled(hour)});
        if let Some(dataset) = dataset {
            brand["datasetId"] = json!(format!("urn:ngsi-ld:Dataset:{dataset}"));
        }
        brand
    }

    /// The deletion of the default `brand` at `hour`, which carries no
    /// `observedAt` (clause 4.5.7).
    fn deletion(hour: u32) -> Value {
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": spelled(hour)})
    }

    /// The hours of the instances of `brands` that are in effect in `interval`.
    async fn in_effect(brands: &[Value], interval: TimeInterval) -> Vec<DateTime<Utc>> {
        let mut part = answered(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "brand": brands})).await;
        let window = TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(interval).build();
        retain_in_effect(&mut part, window);
        part.instances().filter_map(|(_, instance)| placed_on(instance, TimeProp::Observed)).collect()
    }

    /// The window opens at 08:00: the latest instance of each dataset by then
    /// stays beside the ones inside it, a deletion among them.
    #[tokio::test]
    async fn the_latest_instance_of_each_dataset_before_the_window_counts() {
        let brands = [
            brand("a", 5, None),
            brand("b", 6, None),
            brand("c", 5, Some("x")),
            deletion(7),
            deletion(9),
            brand("d", 10, None),
            brand("e", 12, None),
        ];
        let window = TimeInterval::Between { from: at(8), to: at(12) };
        assert_eq!(in_effect(&brands, window).await, [at(5), at(7), at(9), at(10)]);
        assert_eq!(in_effect(&brands, TimeInterval::Before(at(8))).await, [at(5), at(6), at(5), at(7)]);
    }

    /// Clause 4.11: a window holds the instant it opens at, so an instance placed
    /// there leaves none before it in effect.
    #[tokio::test]
    async fn an_instance_at_the_opening_ends_the_ones_before_it() {
        let brands = [brand("a", 6, None), brand("b", 8, None)];
        assert_eq!(in_effect(&brands, TimeInterval::After(at(8))).await, [at(8)]);
    }
}
