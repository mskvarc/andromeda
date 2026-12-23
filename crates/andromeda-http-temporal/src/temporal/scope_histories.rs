//! The Scope histories the context sources answered a request for them with
//! (temporal aggregation grouping extension).
//!
//! No parameter of clause 5.7.4 asks for the Scope alone, so its history comes
//! beside an instance of each Attribute the source holds. Those answer nothing
//! that was asked, and an entity a source states no Scope of is keyed by nothing
//! it holds.

use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;

/// `sources` with the Scope history of each entity alone, less the entities
/// without one.
pub(super) fn scope_histories(mut sources: Vec<ForwardedTemporalEntities>) -> Vec<ForwardedTemporalEntities> {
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
    use crate::{temporal::scope_histories::scope_histories, test_history::held_history};
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use sonic_rs::json;

    /// An entity whose source states no Scope would be aggregated again for
    /// nothing.
    #[tokio::test]
    async fn only_the_scope_of_an_answer_is_kept_and_only_of_an_entity_that_has_one() {
        let speed = json!([{"type": "Property", "value": 1, "observedAt": "2026-11-06T08:00:00Z"}]);
        let scope = json!([{"type": "Property", "value": "/a", "observedAt": "2026-11-06T06:00:00Z"}]);
        let entities = vec![
            held_history(json!({"id": "urn:ngsi-ld:Van:1", "type": "Van", "speed": speed, "scope": scope})).await,
            held_history(json!({"id": "urn:ngsi-ld:Van:2", "type": "Van", "speed": speed})).await,
        ];
        let sources = scope_histories(vec![ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }]);
        let kept: Vec<(String, Vec<bool>)> = sources
            .iter()
            .flat_map(|source| &source.entities)
            .filter_map(TemporalHistory::instances)
            .map(|document| {
                let scopes = document.instances().map(|(name, _)| name.is_scope()).collect();
                (document.id().map_or_default(ToString::to_string), scopes)
            })
            .collect();
        pretty_assertions::assert_eq!(kept, vec![("urn:ngsi-ld:Van:1".to_owned(), vec![true])]);
    }
}
