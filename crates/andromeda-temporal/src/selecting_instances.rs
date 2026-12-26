//! The instances a source of an aggregated query answers only for the `attrs`
//! list to select its entity by (clause 5.7.4.4).
//!
//! A source that keeps the datasets a query names is asked for the latest
//! instances of every dataset beside its aggregates. An entity it left out of
//! those, or whose registration lists other datasets alone, joins the answers
//! with these instances. None of a named dataset among them says that step S8
//! leaves the entity without an instance, so nothing is aggregated of it, and it
//! stays in the result as the aggregated representation has an entity without an
//! Attribute.

use crate::{dataset_narrowing::holds_a_selected_dataset, error::TemporalError, service::TemporalService};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::{aggregated_entity::compacted_types, entity_compactor::EntityCompactor};
use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use std::mem;

impl TemporalService {
    /// Take every history of `answered` that holds instances, and none of a
    /// dataset `params` names, out of the answers, and leave its entity in its
    /// place without an aggregated Attribute, typed under `context`. An entity
    /// answered without any instance is one of them, and none is when the query
    /// names no dataset.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when `context` does not resolve.
    pub async fn take_selecting_instances(
        &self,
        answered: &mut [TemporalHistory],
        params: &TemporalQueryParameters,
        context: &ContextSpec,
    ) -> Result<Vec<TemporalHistory>, TemporalError> {
        let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
        let compactor = self.engine().compactor(context);
        let compactor = EntityCompactor::new(&compactor);
        let mut taken = Vec::new();
        for history in answered {
            let named = match history {
                TemporalHistory::Instances(document) if !holds_a_selected_dataset(document, &datasets) => document.id().map(|id| (id, document.types())),
                TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => None,
            };
            if let Some((id, types)) = named {
                // clone: the identifier stays with the instances taken out too
                let without_attributes = AggregatedTemporalEntity::without_attributes(id.clone(), compacted_types(types, compactor.names().await?));
                taken.push(mem::replace(history, TemporalHistory::Aggregates(without_attributes)));
            }
        }
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        gathered_fixture::{aggregates, context, held_names},
        stub_broker::{StubBroker, service},
    };
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pct::form;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    const AT: &str = "2024-01-01T00:00:00Z";

    /// What `query` takes out of the answer of the vehicle whose `speed` is
    /// `speed`, and the entity left there.
    async fn taken(query: &str, speed: Option<Value>) -> (usize, TemporalHistory) {
        let mut vehicle = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": AT}],
        });
        if let Some(speed) = speed {
            vehicle["speed"] = speed;
        }
        let params: TemporalQueryParameters = form::from_str(query).expect("a valid temporal query");
        let mut histories = [TemporalHistory::Instances(answered(&vehicle).await), aggregates(&["velocity"])];
        let taken = service(StubBroker::new([]))
            .take_selecting_instances(&mut histories, &params, &context())
            .await
            .expect("the context resolves");
        assert_eq!(held_names(&histories)[1], ["velocity"], "aggregates are of the named datasets");
        let [vehicle, _] = histories;
        (taken.len(), vehicle)
    }

    /// Step S8 leaves the entity without an Attribute, whose instances of
    /// another dataset are none of the answer.
    #[tokio::test]
    async fn an_entity_of_other_datasets_stays_aggregated_without_an_attribute() {
        let default = json!([{"type": "Property", "value": 1, "observedAt": AT}]);
        for speed in [Some(default), None] {
            let (count, left) = taken("datasetId=urn:ngsi-ld:Dataset:a", speed).await;
            assert_eq!(count, 1);
            let TemporalHistory::Aggregates(entity) = left else {
                panic!("the aggregated representation");
            };
            assert_eq!((entity.id.as_str(), entity.is_empty()), ("urn:ngsi-ld:Vehicle:1", true));
            assert_eq!(entity.type_.into_names().iter().map(ToString::to_string).collect::<Vec<_>>(), ["Vehicle"]);
        }
    }

    /// An instance of a named dataset is history the source did not aggregate,
    /// and a query naming none has no other dataset.
    #[tokio::test]
    async fn an_entity_with_an_instance_of_a_named_dataset_keeps_its_instances() {
        let both = json!([
            {"type": "Property", "value": 1, "observedAt": AT},
            {"type": "Property", "value": 2, "observedAt": AT, "datasetId": "urn:ngsi-ld:Dataset:a"},
        ]);
        for query in ["datasetId=urn:ngsi-ld:Dataset:a", "datasetId=@none", "attrs=speed"] {
            let (count, left) = taken(query, Some(both.clone())).await;
            assert_eq!((count, left.instance_count()), (0, 3), "{query}");
        }
    }
}
