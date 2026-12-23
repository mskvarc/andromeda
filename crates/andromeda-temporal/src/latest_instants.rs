//! The instant the Attributes of an aggregated entity end at, as the latest
//! instance of each says (clauses 4.5.19.1 and 5.7.4.4).
//!
//! A Context Source reports a whole-range period that ends on the last instance
//! it aggregated. It isn't told which Attributes the answer is reduced to, so
//! that instance may be of one the answer leaves out. The latest instance of an
//! Attribute is the last one an aggregate of it holds. A deletion says nothing of
//! it: clause 4.5.7 gives a deletion no value, so it is in no aggregate, and the
//! instance before it isn't known.

use crate::{dataset_narrowing::named_instances, error::TemporalError, service::TemporalService};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::document::{instance_document::InstanceDocument, written_value::ValueSlot};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, hash_map::Entry};

/// The most recent instant of each Attribute of the entities a request for
/// their latest instances answered, by the expanded name; `None` for one its
/// latest instance doesn't say it of.
#[derive(Debug, Default)]
pub struct LatestInstants(HashMap<Identifier, HashMap<AttributeName, Option<DateTime<Utc>>>>);

impl LatestInstants {
    /// What `latest`, the latest instances of the query of `params`, says of
    /// the datasets the query names.
    #[must_use]
    pub fn of<'h>(latest: impl IntoIterator<Item = &'h TemporalHistory>, params: &TemporalQueryParameters) -> LatestInstants {
        let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
        let timeproperty = params.timeproperty_or_default();
        let mut entities: HashMap<Identifier, HashMap<AttributeName, Option<DateTime<Utc>>>> = HashMap::new();
        for document in latest.into_iter().filter_map(TemporalHistory::instances) {
            let Some(entity_id) = document.id() else {
                continue;
            };
            // clone: the instants outlive the instances they are read from
            let attributes = entities.entry(entity_id.clone()).or_default();
            for (name, instance) in named_instances(document, &datasets) {
                let instant = aggregated_instant(instance, timeproperty);
                match attributes.entry(name.clone()) {
                    Entry::Occupied(mut known) => *known.get_mut() = known.get().zip(instant).map(|(known, instant)| known.max(instant)),
                    Entry::Vacant(vacant) => {
                        vacant.insert(instant);
                    }
                }
            }
        }
        LatestInstants(entities)
    }

    /// The most recent instant of the Attribute `attribute` of `entity_id`, when
    /// it is known.
    fn instant(&self, entity_id: &Identifier, attribute: &str) -> Option<DateTime<Utc>> {
        self.0.get(entity_id)?.get(attribute).copied().flatten()
    }
}

/// The instant `instance` is aggregated at; `None` for a deletion, or for one
/// without an instant on `timeproperty`.
fn aggregated_instant(instance: &InstanceDocument, timeproperty: TimeProp) -> Option<DateTime<Utc>> {
    match instance.value() {
        ValueSlot::Remove(_) => None,
        ValueSlot::Absent | ValueSlot::Set(_) if instance.deleted_at().is_some() => None,
        ValueSlot::Absent | ValueSlot::Set(_) => instance.instant_on(timeproperty),
    }
}

impl TemporalService {
    /// The instant the Attributes of each of `aggregated` end at, the most
    /// recent `latest` knows of any of them; `None` when it doesn't know one of
    /// them. `context` is the request context, whose names the aggregates carry.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when the name of an aggregated
    /// Attribute does not expand through `context`.
    pub async fn ends_of_aggregates(
        &self,
        aggregated: &[&TemporalHistory],
        latest: &LatestInstants,
        context: &ContextSpec,
    ) -> Result<Option<HashMap<Identifier, DateTime<Utc>>>, TemporalError> {
        let index = self.aggregated_index(aggregated.iter().copied(), context).await?;
        let mut ends: HashMap<Identifier, DateTime<Utc>> = HashMap::new();
        for history in aggregated {
            let entity = match history {
                TemporalHistory::Aggregates(entity) => entity,
                TemporalHistory::Instances(_) => continue,
            };
            for name in entity.attrs.keys() {
                let known = index
                    .expanded(name.as_str())
                    .and_then(|attribute| latest.instant(&entity.id, attribute.as_str()));
                let Some(instant) = known else {
                    return Ok(None);
                };
                // clone: the ends outlive the entities they are of
                ends.entry(entity.id.clone()).and_modify(|end| *end = instant.max(*end)).or_insert(instant);
            }
        }
        Ok(Some(ends))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        gathered_fixture::{aggregates, context},
        latest_instants::LatestInstants,
        stub_broker::{StubBroker, service, uri},
    };
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use chrono::Timelike;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    /// The hour the aggregates of the attributes `names` end at, as the latest
    /// instances `speed` and `brand` of a query of `params` say.
    async fn end(names: &[&str], params: &str, speed: &Value, brand: &Value) -> Option<u32> {
        let vehicle = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": "2024-01-01T23:00:00Z"}],
            "speed": speed,
            "brand": brand,
        });
        let params: TemporalQueryParameters = serde_urlencoded::from_str(params).expect("a valid temporal query");
        let latest = LatestInstants::of(&[TemporalHistory::Instances(answered(&vehicle).await)], &params);
        let ends = service(StubBroker::new([]))
            .ends_of_aggregates(&[&aggregates(names)], &latest, &context())
            .await
            .expect("every name expands")?;
        Some(ends[&uri("urn:ngsi-ld:Vehicle:1")].hour())
    }

    fn observed(hour: u32, dataset: Option<&str>) -> Value {
        let mut instance = json!({"type": "Property", "value": 1, "observedAt": format!("2024-01-01T{hour:02}:00:00Z")});
        if let Some(dataset) = dataset {
            instance["datasetId"] = json!(dataset);
        }
        instance
    }

    /// An attribute the aggregates don't hold ends none of them, and neither
    /// does the Scope.
    #[tokio::test]
    async fn an_aggregate_ends_on_the_latest_instance_of_the_attributes_it_holds() {
        let (speed, brand) = (json!([observed(12, None)]), json!([observed(16, None)]));
        for (names, hour) in [(&["velocity"][..], 12), (&["brand"], 16), (&["velocity", "brand"], 16)] {
            assert_eq!(end(names, "", &speed, &brand).await, Some(hour), "{names:?}");
        }
        assert_eq!(end(&["velocity", "colour"], "", &speed, &brand).await, None, "nothing says where colour ends");
    }

    /// Step S8 of clause 5.7.4.4 leaves the instances of the other datasets
    /// out. The latest one of another dataset alone doesn't say where a named
    /// one ends.
    #[tokio::test]
    async fn only_an_instance_of_a_named_dataset_ends_an_aggregate() {
        let named = "urn:ngsi-ld:Dataset:a";
        let speed = json!([observed(12, Some(named)), observed(14, None)]);
        for (params, hour) in [
            ("", Some(14)),
            ("datasetId=urn:ngsi-ld:Dataset:a", Some(12)),
            ("datasetId=@none,urn:ngsi-ld:Dataset:a", Some(14)),
            ("datasetId=urn:ngsi-ld:Dataset:b", None),
        ] {
            assert_eq!(end(&["velocity"], params, &speed, &json!([])).await, hour, "{params}");
        }
    }

    /// Clause 4.5.7: a deletion carries no value, so no aggregate holds it.
    #[tokio::test]
    async fn a_deletion_does_not_say_where_an_aggregate_ends() {
        let deletion = json!({
            "type": "Property",
            "value": "urn:ngsi-ld:null",
            "observedAt": "2024-01-01T15:00:00Z",
            "deletedAt": "2024-01-01T15:00:00Z",
        });
        for speed in [json!([deletion]), json!([observed(12, Some("urn:ngsi-ld:Dataset:a")), deletion])] {
            assert_eq!(end(&["velocity"], "", &speed, &json!([observed(16, None)])).await, None, "{speed}");
        }
    }

    /// The instant is of the Temporal Property the query is on.
    #[tokio::test]
    async fn an_aggregate_ends_on_the_temporal_property_of_the_query() {
        let mut speed = observed(12, None);
        speed["modifiedAt"] = json!("2024-01-01T18:00:00Z");
        for (params, hour) in [("", Some(12)), ("timeproperty=modifiedAt", Some(18)), ("timeproperty=createdAt", None)] {
            let speed = json!([speed.clone()]);
            assert_eq!(end(&["velocity"], params, &speed, &json!([])).await, hour, "{params}");
        }
    }
}
