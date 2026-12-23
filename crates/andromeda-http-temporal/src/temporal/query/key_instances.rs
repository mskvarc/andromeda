//! The instances the context sources hold of the attributes a grouped query keys
//! its aggregates by the value of (temporal aggregation grouping extension).
//!
//! A source is told the Attributes the client aggregates, and answers with an
//! entity only when it holds one of them, so it says nothing of the key
//! attribute of an entity it holds the key of alone, and the window it is asked
//! leaves out the value in effect when the window opens. The sources are asked
//! for both once the entities are known, with the standard parameters of clause
//! 5.7.4, so a source needs no extension of its own to key what this broker
//! aggregates.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    collect_temporal_warnings,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
    },
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_temporal::{
    merged_parts::{EntityParts, LocalPart},
    service::TemporalService,
    value_keys::{KeyInstances, ValueKeys},
};
use std::collections::{HashMap, HashSet};

/// The value keys of a query, and what the sources hold of them.
#[derive(Default)]
pub(crate) struct GatheredKeys {
    /// The keys; `None` when no attribute keys the aggregates.
    pub(crate) keys: Option<ValueKeys>,
    /// The instances the sources answered of them, by the entity they belong
    /// to.
    documents: HashMap<Identifier, Vec<TemporalDocument>>,
    /// The clause 6.3.17 warnings of the rounds that asked for them.
    pub(crate) warnings: Vec<NgsiLdWarning>,
}

impl GatheredKeys {
    /// The entities of `held_here` a source holds a key instance of and no
    /// other part, as `answered` says.
    pub(crate) fn keying_the_local_part_alone(&self, held_here: &HashSet<Identifier>, answered: impl Fn(&Identifier) -> bool) -> Vec<Identifier> {
        self.documents
            .keys()
            .filter(|entity_id| held_here.contains(*entity_id) && !answered(entity_id))
            .cloned() // clone: the list outlives the documents taken of each entity
            .collect()
    }

    /// The parts of `entity_id` the aggregation reads: the documents `answered`
    /// of it, its local part when `held_here` names it, and the key instances,
    /// which are taken.
    pub(crate) fn parts_of(&mut self, entity_id: Identifier, answered: Vec<TemporalDocument>, held_here: &HashSet<Identifier>) -> EntityParts {
        EntityParts {
            local: LocalPart::of(&entity_id, held_here, self.keys.as_ref()),
            keys: self.documents.remove(&entity_id).unwrap_or_default(),
            entity_id,
            answered,
        }
    }

    /// Whether a source holds a key instance of `entity_id`.
    pub(crate) fn key(&self, entity_id: &Identifier) -> bool {
        self.documents.contains_key(entity_id)
    }

    /// Keep the instances `sources` answered of the entities of `asked_for`.
    fn gather(&mut self, sources: Vec<ForwardedTemporalEntities>, asked_for: &[Identifier]) {
        self.warnings.extend(collect_temporal_warnings(&sources));
        let documents = sources
            .into_iter()
            .flat_map(|source| source.entities)
            .filter_map(TemporalHistory::into_instances);
        for document in documents {
            // clone: the identifier cannot stay borrowed from the document it gathers
            if let Some(entity_id) = document.id().filter(|entity_id| asked_for.contains(entity_id)).cloned() {
                self.documents.entry(entity_id).or_default().push(document);
            }
        }
    }
}

/// Ask the sources for the key instances of every entity the query of
/// `request` may answer: those `held_here` names, and those they answered it
/// with in `history`. Nothing is asked when no attribute keys its aggregates.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`], and the classified failure of
/// expanding a key or a projection term.
pub(crate) async fn gather_key_instances(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    held_here: &HashSet<Identifier>,
    history: Option<&ForwardedHistory>,
) -> Result<GatheredKeys, ProblemResponse> {
    let GatheringRequest { target, query } = request;
    let Some(keys) = service.value_keys(query.params, query.context).await.with_instance(query.instance)? else {
        return Ok(GatheredKeys::default());
    };
    let mut gathered = GatheredKeys {
        keys: Some(keys.clone()), // clone: the gathering keeps the keys its rounds are asked for
        ..GatheredKeys::default()
    };
    let Some(history) = history else {
        return Ok(gathered);
    };
    let answered = history.sources.iter().flat_map(|source| &source.entities).filter_map(TemporalHistory::id);
    let distinct: HashSet<&Identifier> = held_here.iter().chain(answered).collect();
    if distinct.is_empty() {
        return Ok(gathered);
    }
    // clone: the queries own the identifiers they name
    let entities: Vec<Identifier> = distinct.into_iter().cloned().collect();
    let asked = |reach: HistoryReach| TemporalForwarding {
        split: SplitEntities::Complete,
        reach,
        round: ForwardingRound::FollowUp {
            asked: SourceReach::Excluding(&history.failing),
        },
        ..sources
    };
    if asked_apart(sources.split, request) {
        // clone: each round's query owns the identifiers it names
        let inside = query.params.key_instances_in_window(&keys.attributes, entities.clone());
        let answered = forward_temporal_history(
            asked(HistoryReach::Complete),
            QueryScope::Distributed,
            target,
            &inside,
            query.context,
            query.instance,
        )
        .await?;
        let answered = answered.map_or_default(|answered| answered.sources);
        gathered.gather(of_admitted_parts(answered, &keys, history), &entities);
    }
    // clone: the entities still say which answers of the round are taken
    if let Some(before) = query.params.key_instances_before_window(&keys.attributes, entities.clone()) {
        let answered = forward_temporal_history(
            asked(HistoryReach::AsAnswered),
            QueryScope::Distributed,
            target,
            &before,
            query.context,
            query.instance,
        )
        .await?;
        gathered.gather(answered.map_or_default(|answered| answered.sources), &entities);
    }
    Ok(gathered)
}

/// Whether the key instances of the window are asked for beside the query's own
/// answers: under `splitEntities` a source answers it with every instance it
/// holds in the window, and otherwise with the ones `attrs`, the filters and
/// the `datasetId`s leave.
fn asked_apart(split: SplitEntities, request: GatheringRequest<'_>) -> bool {
    let params = request.query.params;
    match split {
        SplitEntities::Split => false,
        SplitEntities::Complete => params.attrs.is_some() || params.narrows_merged_instances(),
    }
}

/// `answered`, without the instances of the parts `history` says their source
/// left out of its answer to the query, where `keys` are shown and those would
/// be shown with them.
fn of_admitted_parts(mut answered: Vec<ForwardedTemporalEntities>, keys: &ValueKeys, history: &ForwardedHistory) -> Vec<ForwardedTemporalEntities> {
    match keys.of_an_unselected_part {
        KeyInstances::Every => {}
        KeyInstances::BeforeTheWindow => {
            let admitted: HashSet<(Option<&Identifier>, &Identifier)> = history
                .sources
                .iter()
                .flat_map(|source| {
                    source
                        .entities
                        .iter()
                        .filter_map(|entity| Some((source.registration_id.as_ref(), entity.id()?)))
                })
                .collect();
            for source in &mut answered {
                let registration = source.registration_id.as_ref();
                source
                    .entities
                    .retain(|entity| entity.id().is_some_and(|id| admitted.contains(&(registration, id))));
            }
        }
    }
    answered
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::query::{
            forwarding::ForwardedHistory,
            key_instances::{GatheredKeys, of_admitted_parts},
        },
        test_history::held_history,
    };
    use andromeda_federation::{
        outcome::ForwardedTemporalEntities,
        result_budget::{ResultBudget, ResultLimits},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_temporal::{
        merged_parts::LocalPart,
        value_keys::{KeyInstances, ValueKeys},
    };
    use sonic_rs::json;
    use std::{collections::HashSet, num::NonZeroU32};

    fn id(raw: &str) -> Identifier {
        raw.parse().expect("a valid identifier")
    }

    fn truck(number: u32) -> Identifier {
        id(&format!("urn:ngsi-ld:Truck:{number}"))
    }

    /// What the registration `name` answered: a zone of each truck of `numbers`.
    async fn answered(name: &str, numbers: &[u32]) -> ForwardedTemporalEntities {
        let mut entities = Vec::new();
        for number in numbers {
            let zone = json!([{"type": "Property", "value": "north", "observedAt": "2026-11-06T08:00:00Z"}]);
            entities.push(held_history(json!({"id": truck(*number).to_string(), "type": "Truck", "zone": zone})).await);
        }
        ForwardedTemporalEntities {
            registration_id: Some(id(&format!("urn:ngsi-ld:ContextSourceRegistration:{name}"))),
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// A part its source left out of the answer to the query keys the others
    /// unless the response would show its instances.
    #[tokio::test]
    async fn a_part_left_out_of_the_answer_keys_the_others_unless_the_key_is_shown() {
        let history = ForwardedHistory {
            sources: vec![answered("b", &[1]).await],
            budget: ResultBudget::new(ResultLimits {
                distinct_entities: NonZeroU32::MIN,
                source_rows: NonZeroU32::MIN,
            }),
            refusing: Vec::new(),
            failing: Vec::new(),
            unjudged: Vec::new(),
        };
        for (of_an_unselected_part, kept) in [(KeyInstances::Every, vec![1, 2, 1]), (KeyInstances::BeforeTheWindow, vec![1])] {
            let keys = ValueKeys {
                attributes: vec!["zone".parse().expect("an attribute name")],
                of_an_unselected_part,
            };
            let admitted = of_admitted_parts(vec![answered("b", &[1, 2]).await, answered("c", &[1]).await], &keys, &history);
            let entities: Vec<&Identifier> = admitted.iter().flat_map(|source| &source.entities).filter_map(TemporalHistory::id).collect();
            pretty_assertions::assert_eq!(entities, kept.into_iter().map(truck).collect::<Vec<_>>().iter().collect::<Vec<_>>());
        }
    }

    /// A source may answer an entity it was not asked for; only those asked for
    /// are keyed by what it holds.
    #[tokio::test]
    async fn only_the_entities_asked_for_are_keyed() {
        let mut gathered = GatheredKeys::default();
        gathered.gather(vec![answered("b", &[1, 2]).await, answered("c", &[1]).await], &[truck(1)]);
        assert!(gathered.key(&truck(1)) && !gathered.key(&truck(2)));
        let held = HashSet::from([truck(1)]);
        pretty_assertions::assert_eq!(gathered.keying_the_local_part_alone(&held, |_| false), vec![truck(1)]);
        pretty_assertions::assert_eq!(gathered.keying_the_local_part_alone(&held, |_| true), Vec::new());
        let parts = gathered.parts_of(truck(1), Vec::new(), &held);
        pretty_assertions::assert_eq!((parts.local, parts.keys.len()), (LocalPart::Included, 2));
    }
}
