//! The `datasetId`s of a query, applied to the merged Temporal Evolutions
//! (clause 5.7.4.4 step S8).
//!
//! The store keeps the instances of the named datasets of the history this
//! broker holds. The filters and the `attrs` list of a split query read the
//! instances of every dataset of a merged entity, so the sources answer some of
//! the others: every one of them for a filter, the latest of each listed
//! attribute for the list. What they answered is narrowed here, once the filters
//! and the list selected the entities. An answered instance this broker holds a
//! later version of, in whichever dataset, has left before, as the parts were
//! merged. "Remove all Attributes without remaining Attribute instances" reads no
//! Entity, so one left without any stays.
//!
//! An aggregate is of the instances of one dataset, so an aggregate a source
//! answered of another is left out whole.

use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

/// Keep, of every one of `histories`, the instances of the datasets `params`
/// names, all of them when it names none.
///
/// The Scope has no `datasetId` (clause 4.18) and is no Attribute the step
/// reads, so it stays whole.
pub fn narrow_to_datasets(histories: &mut [TemporalHistory], params: &TemporalQueryParameters) {
    let filter = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
    if filter == DatasetFilter::Unfiltered {
        return;
    }
    for history in histories {
        match history {
            TemporalHistory::Instances(document) => {
                document.narrow_instances(|name, instance| name.is_scope() || filter.selects(instance.dataset_id()));
            }
            TemporalHistory::Aggregates(entity) => entity.retain_datasets(|dataset_id| filter.selects(dataset_id)),
        }
    }
}

/// Whether step S8 leaves `document` an instance of an Attribute under
/// `datasets`, the ones the query names. A query that names none leaves every
/// document as it is, one without an instance included.
#[must_use]
pub fn holds_a_selected_dataset(document: &TemporalDocument, datasets: &DatasetFilter) -> bool {
    *datasets == DatasetFilter::Unfiltered || named_instances(document, datasets).next().is_some()
}

/// The instances of an Attribute `document` holds in `datasets`, or in any when
/// they name none, each with the expanded name of its Attribute.
pub fn named_instances<'h>(document: &'h TemporalDocument, datasets: &'h DatasetFilter) -> impl Iterator<Item = (&'h AttributeName, &'h InstanceDocument)> {
    document
        .instances()
        .filter(|(name, instance)| !name.is_scope() && datasets.selects(instance.dataset_id()))
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        dataset_narrowing::{holds_a_selected_dataset, named_instances, narrow_to_datasets},
        gathered_fixture::{BRAND, SCOPE, SPEED, held_names},
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    const AT: &str = "2024-01-01T00:00:00Z";

    /// A vehicle whose `speed` is read by default and in dataset a, and whose
    /// `brand` is known by default alone.
    async fn vehicle() -> TemporalHistory {
        TemporalHistory::Instances(
            answered(&json!({
                "id": "urn:ngsi-ld:Vehicle:1",
                "type": "Vehicle",
                "scope": [{"type": "Property", "value": "/Madrid", "observedAt": AT}],
                "speed": [
                    {"type": "Property", "value": 1, "observedAt": AT},
                    {"type": "Property", "value": 2, "observedAt": AT, "datasetId": "urn:ngsi-ld:Dataset:a"},
                ],
                "brand": [{"type": "Property", "value": "Mercedes", "observedAt": AT}],
            }))
            .await,
        )
    }

    /// Clause 5.7.4.4 step S8: an attribute without an instance of the named
    /// datasets goes, and the entity stays whatever is left of it.
    #[tokio::test]
    async fn the_instances_of_the_named_datasets_stay_and_so_does_the_entity() {
        for (named, attributes, instances) in [
            ("", vec![BRAND, SPEED, SCOPE], 4),
            ("datasetId=urn:ngsi-ld:Dataset:a", vec![SPEED, SCOPE], 2),
            ("datasetId=@none", vec![BRAND, SPEED, SCOPE], 3),
            ("datasetId=@none,urn:ngsi-ld:Dataset:a", vec![BRAND, SPEED, SCOPE], 4),
            ("datasetId=urn:ngsi-ld:Dataset:b", vec![SCOPE], 1),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(named).expect("a valid temporal query");
            let mut histories = [vehicle().await];
            let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
            let left = histories[0].instances().is_some_and(|document| holds_a_selected_dataset(document, &datasets));
            assert_eq!(left, attributes != [SCOPE], "{named}");
            narrow_to_datasets(&mut histories, &params);
            assert_eq!(held_names(&histories), [attributes], "{named}");
            assert_eq!(histories[0].instance_count(), instances, "{named}");
        }
    }

    /// Without a named dataset an entity stays with or without an instance. The
    /// Scope is no Attribute, so its history is none of its instances.
    #[tokio::test]
    async fn a_scope_alone_is_no_instance_of_any_dataset() {
        let scoped = answered(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": AT}],
        }))
        .await;
        assert!(holds_a_selected_dataset(&scoped, &DatasetFilter::Unfiltered));
        assert_eq!(named_instances(&scoped, &DatasetFilter::Unfiltered).count(), 0);
        let held = vehicle().await;
        let named = held.instances().map(|document| named_instances(document, &DatasetFilter::Unfiltered).count());
        assert_eq!(named, Some(3));
    }

    /// An aggregate is of one dataset, so it stays or goes whole, and the entity
    /// stays whatever is left of it.
    #[test]
    fn the_aggregates_of_the_named_datasets_stay_and_so_does_the_entity() {
        let average = |dataset: Option<&str>| {
            let mut attribute = json!({"type": "Property", "avg": [[1, AT, "2024-01-01T01:00:00Z"]]});
            if let Some(dataset) = dataset {
                attribute["datasetId"] = json!(dataset);
            }
            attribute
        };
        for (named, speeds, brand) in [
            ("", 2, true),
            ("datasetId=urn:ngsi-ld:Dataset:a", 1, false),
            ("datasetId=@none", 1, true),
            ("datasetId=urn:ngsi-ld:Dataset:b", 0, false),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(named).expect("a valid temporal query");
            let raw = RawJson::validated(
                json!({
                    "id": "urn:ngsi-ld:Vehicle:1",
                    "type": "Vehicle",
                    "speed": [average(None), average(Some("urn:ngsi-ld:Dataset:a"))],
                    "brand": average(None),
                })
                .to_string(),
            )
            .expect("raw JSON");
            let entity = AggregatedTemporalEntity::from_node(raw.piece()).expect("an aggregated entity");
            let mut histories = [TemporalHistory::Aggregates(entity)];
            narrow_to_datasets(&mut histories, &params);
            let TemporalHistory::Aggregates(entity) = &histories[0] else {
                panic!("an aggregated entity");
            };
            assert_eq!(entity.attrs.get("speed").map_or(0, Vec::len), speeds, "{named}");
            assert_eq!(entity.attrs.contains_key("brand"), brand, "{named}");
        }
    }
}
