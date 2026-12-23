//! The `datasetId`s of a query, applied to the merged Temporal Evolutions
//! (clause 5.7.4.4 step S8).
//!
//! The store keeps the instances of the named datasets of the history this
//! broker holds. A split query is forwarded without them, since the filters it
//! applies to a merged entity read the instances of every dataset, so the
//! instances the sources answered are narrowed here, once the filters and the
//! `attrs` list selected the entities. "Remove all Attributes without remaining
//! Attribute instances" reads no Entity, so one left without any stays.
//!
//! An aggregated evolution is aggregated over the narrowed instances alone and
//! holds no other.

use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_ngsi_ld_render::temporal::entity::is_scope_attribute;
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
                document.narrow_instances(|name, instance| is_scope_attribute(name) || filter.selects(instance.dataset_id()));
            }
            TemporalHistory::Aggregates(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answered_fixture::answered,
        dataset_narrowing::narrow_to_datasets,
        gathered_fixture::{BRAND, SCOPE, SPEED, held_names},
    };
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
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
            narrow_to_datasets(&mut histories, &params);
            assert_eq!(held_names(&histories), [attributes], "{named}");
            assert_eq!(histories[0].instance_count(), instances, "{named}");
        }
    }
}
