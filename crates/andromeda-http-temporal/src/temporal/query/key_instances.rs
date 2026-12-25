//! What the context sources hold that a grouped query keys its aggregates by: the
//! instances of the attributes it groups by the value of, and the Scope (temporal
//! aggregation grouping extension).
//!
//! A source is told the Attributes the client aggregates, and answers with an
//! entity only when it holds one of them, so it says nothing of the key
//! attribute of an entity it holds the key of alone, and the window it is asked
//! leaves out the value in effect when the window opens and the deletion that ended
//! one. The sources are asked for all of them once the entities are known, with the
//! standard parameters of clause 5.7.4, so a source needs no extension of its own
//! to key what this broker aggregates. The Scope comes with no answer that names an
//! Attribute, so it is asked for apart ([`crate::temporal::scope_histories`]).
//!
//! Every one of these requests names the entities. The filters and the window of the
//! query do not travel with it, so without the names a source would answer each
//! entity of the type it holds, whatever the query matched. A value is asked for in
//! up to three requests and the Scope in one, or two. Each goes to every
//! information block that offers what is asked for, once for each 8 KB of
//! identifiers, whose number `federation.query.max_entities` bounds. The instances
//! of the window, the deletions and the Scope events they bring are charged to
//! `federation.query.max_instances`.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
    },
    scope_histories::gather_scope_histories,
};
use andromeda_entity_map::contribution::{AnswerExtent, SourceContribution};
use andromeda_federation::{
    dataset_keeping::DatasetKeeping,
    entity_result::temporal_contributions_of,
    outcome::ForwardedTemporalEntities,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_temporal::{
    key_placement::placed_on,
    merged_parts::{EntityParts, LocalPart},
    service::TemporalService,
    value_keys::{KeyInstances, ScopeKey, ValueKeys},
};
use futures::FutureExt;
use std::collections::{HashMap, HashSet};

/// The value keys of a query, and what the sources hold of them.
#[derive(Default)]
pub(crate) struct GatheredKeys {
    /// The keys; `None` when nothing in effect keys the aggregates.
    pub(crate) keys: Option<ValueKeys>,
    /// The instances the sources answered of them, by the entity they belong
    /// to.
    documents: HashMap<Identifier, Vec<TemporalDocument>>,
    /// The clause 6.3.17 warnings of the rounds that asked for them.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// Which registration answered which of the instances, for the Entity Map
    /// of the read (clause 5.2.39): a query under that map reaches the sources
    /// it lists alone, and groups by what those hold.
    pub(crate) contributions: Vec<SourceContribution>,
}

impl GatheredKeys {
    /// The entities a source holds a key instance or a Scope of.
    pub(crate) fn keyed(&self) -> impl Iterator<Item = &Identifier> {
        self.documents.keys()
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

    /// Keep the instances `sources` answered of the entities of `asked_for`.
    fn gather(&mut self, mut sources: Vec<ForwardedTemporalEntities>, asked_for: &HashSet<Identifier>) {
        for source in &mut sources {
            source.entities.retain(|entity| entity.id().is_some_and(|id| asked_for.contains(id)));
        }
        self.warnings.extend(collect_temporal_warnings(&sources));
        // One without an entity says that its source answered in part.
        let tells_something = |contribution: &SourceContribution| !contribution.entity_ids.is_empty() || contribution.extent == AnswerExtent::InPart;
        self.contributions.extend(temporal_contributions_of(&sources).filter(tells_something));
        let documents = sources
            .into_iter()
            .flat_map(|source| source.entities)
            .filter_map(TemporalHistory::into_instances);
        for document in documents {
            // clone: the identifier cannot stay borrowed from the document it gathers
            if let Some(entity_id) = document.id().cloned() {
                self.documents.entry(entity_id).or_default().push(document);
            }
        }
    }
}

/// Ask the sources for the key instances of every entity the query of
/// `request` may answer: those `held_here` names, and those they answered it
/// with in `history`. Nothing is asked when nothing in effect keys its
/// aggregates.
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
    let query = request.query;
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
    // clone: the queries own the identifiers they name
    let entities: HashSet<Identifier> = held_here.iter().chain(answered).cloned().collect();
    if entities.is_empty() {
        return Ok(gathered);
    }
    let named = || entities.iter().cloned().collect();
    let asking = |reach: HistoryReach, params| ask(sources, &history.failing, reach, request, params);
    let keeping = DatasetKeeping::of(query.params, sources.split);
    if !keys.attributes.is_empty() {
        if asked_apart(sources.split, keeping, query.params) {
            let inside = query.params.key_instances_in_window(&keys.attributes, named());
            let answered = asking(HistoryReach::Complete(ScopeStanding::LeftOut), inside).await?;
            gathered.gather(of_admitted_parts(answered, &keys, history, query.params), &entities);
        }
        if let Some(before) = query.params.key_instances_before_window(&keys.attributes, named()) {
            gathered.gather(asking(HistoryReach::AsAnswered, before).await?, &entities);
        }
        if let Some(deletions) = query.params.key_deletions_before_the_end(&keys.attributes, named()) {
            let answered = asking(HistoryReach::Complete(ScopeStanding::LeftOut), deletions).await?;
            gathered.gather(of_admitted_parts(answered, &keys, history, query.params), &entities);
        }
    }
    match keys.scope {
        ScopeKey::Keyed => {
            let histories = gather_scope_histories(query.params, &entities, |scope| asking(HistoryReach::Scope, scope).boxed()).await?;
            gathered.gather(histories, &entities);
        }
        ScopeKey::Absent => {}
    }
    Ok(gathered)
}

/// Ask the sources for `params`, those of `failing` aside, and answer what each
/// gave of its history as `reach` says.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`].
async fn ask(
    sources: TemporalForwarding<'_>,
    failing: &[Identifier],
    reach: HistoryReach,
    GatheringRequest { target, query }: GatheringRequest<'_>,
    params: TemporalQueryParameters,
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    let asked = TemporalForwarding {
        split: SplitEntities::Complete,
        reach,
        round: ForwardingRound::FollowUp {
            asked: SourceReach::Excluding(failing),
        },
        ..sources
    };
    let answered = forward_temporal_history(asked, QueryScope::Distributed, target, &params, query.context, query.instance).await?;
    Ok(answered.map_or_default(|answered| answered.sources))
}

/// Whether the key instances of the window are asked for beside the query's own
/// answers, which hold every instance their sources have in the window but the
/// ones `attrs`, the filters and the `datasetId`s left out there. Under
/// `splitEntities` a source is told the `datasetId`s at most, where `keeping`
/// has it keep them.
fn asked_apart(split: SplitEntities, keeping: DatasetKeeping, params: &TemporalQueryParameters) -> bool {
    match split {
        SplitEntities::Split => params.names_datasets() && keeping != DatasetKeeping::Merge,
        SplitEntities::Complete => params.leaves_out_instances(),
    }
}

/// `answered`, where `keys` are shown without the instances inside the window of
/// `params` of the parts `history` says their source left out of its answer to the
/// query: those would be shown with them.
fn of_admitted_parts(
    mut answered: Vec<ForwardedTemporalEntities>,
    keys: &ValueKeys,
    history: &ForwardedHistory,
    params: &TemporalQueryParameters,
) -> Vec<ForwardedTemporalEntities> {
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
            let opening = params.window().ok().and_then(|window| window.in_effect_start());
            let timeproperty = params.timeproperty_or_default();
            for source in &mut answered {
                let registration = source.registration_id.as_ref();
                source.entities.retain_mut(|entity| match entity {
                    TemporalHistory::Instances(document) if document.id().is_none_or(|id| !admitted.contains(&(registration, id))) => {
                        document.narrow_instances(|_, instance| placed_on(instance, timeproperty).zip(opening).is_some_and(|(at, opening)| at < opening));
                        document.instances().next().is_some()
                    }
                    TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => true,
                });
            }
        }
    }
    answered
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            TemporalQueryParameters,
            query::{
                forwarding::ForwardedHistory,
                key_instances::{GatheredKeys, asked_apart, of_admitted_parts},
            },
        },
        test_history::held_history,
    };
    use andromeda_federation::{dataset_keeping::DatasetKeeping, outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_temporal::{
        merged_parts::LocalPart,
        value_keys::{KeyInstances, ScopeKey, ValueKeys},
    };
    use sonic_rs::json;
    use std::collections::HashSet;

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

    /// A source told less than the whole query answers the instances of the keys
    /// with the others; one that narrowed its answer did not.
    #[test]
    fn the_keys_are_asked_for_apart_where_the_answers_leave_instances_out() {
        for (raw, keeping, split, complete) in [
            ("type=Truck", DatasetKeeping::Sources, false, false),
            ("type=Truck&attrs=speed", DatasetKeeping::Sources, false, true),
            ("type=Truck&q=speed%3E1", DatasetKeeping::Sources, false, true),
            ("type=Truck&datasetId=@none", DatasetKeeping::Sources, true, true),
            ("type=Truck&attrs=speed&datasetId=@none", DatasetKeeping::SourcesBesideSelection, true, true),
            ("type=Truck&q=speed%3E1&datasetId=@none", DatasetKeeping::Merge, false, true),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
            pretty_assertions::assert_eq!(
                (
                    asked_apart(SplitEntities::Split, keeping, &params),
                    asked_apart(SplitEntities::Complete, DatasetKeeping::Sources, &params)
                ),
                (split, complete),
                "{raw}"
            );
        }
    }

    /// A part its source left out of the answer to the query keys the others
    /// unless the response would show its instances. Those before the window are
    /// shown by none.
    #[tokio::test]
    async fn a_part_left_out_of_the_answer_keys_the_others_unless_the_key_is_shown() {
        let history = ForwardedHistory::answered_by(vec![answered("b", &[1]).await]);
        for (of_an_unselected_part, opening, kept) in [
            (KeyInstances::Every, 7, vec![1, 2, 1]),
            (KeyInstances::BeforeTheWindow, 7, vec![1]),
            (KeyInstances::BeforeTheWindow, 9, vec![1, 2, 1]),
        ] {
            let keys = ValueKeys {
                attributes: vec!["zone".parse().expect("an attribute name")],
                scope: ScopeKey::Absent,
                of_an_unselected_part,
            };
            let params: TemporalQueryParameters =
                serde_urlencoded::from_str(&format!("timerel=after&timeAt=2026-11-06T{opening:02}:00:00Z")).expect("a valid temporal query");
            let admitted = of_admitted_parts(vec![answered("b", &[1, 2]).await, answered("c", &[1]).await], &keys, &history, &params);
            let entities: Vec<&Identifier> = admitted.iter().flat_map(|source| &source.entities).filter_map(TemporalHistory::id).collect();
            pretty_assertions::assert_eq!(entities, kept.into_iter().map(truck).collect::<Vec<_>>().iter().collect::<Vec<_>>());
        }
    }

    /// A source may answer an entity it was not asked for; only those asked for
    /// are keyed by what it holds, and named in the Entity Map as its.
    #[tokio::test]
    async fn only_the_entities_asked_for_are_keyed() {
        let mut gathered = GatheredKeys::default();
        let held = HashSet::from([truck(1)]);
        gathered.gather(vec![answered("b", &[1, 2]).await, answered("c", &[1]).await, answered("d", &[2]).await], &held);
        pretty_assertions::assert_eq!(gathered.keyed().collect::<Vec<_>>(), vec![&truck(1)]);
        let contributed: Vec<(&str, &[Identifier])> = gathered
            .contributions
            .iter()
            .map(|contribution| (contribution.registration.as_str(), contribution.entity_ids.as_slice()))
            .collect();
        pretty_assertions::assert_eq!(
            contributed,
            vec![
                ("urn:ngsi-ld:ContextSourceRegistration:b", held.iter().cloned().collect::<Vec<_>>().as_slice()),
                ("urn:ngsi-ld:ContextSourceRegistration:c", held.iter().cloned().collect::<Vec<_>>().as_slice()),
            ]
        );
        let parts = gathered.parts_of(truck(1), Vec::new(), &held);
        pretty_assertions::assert_eq!((parts.local, parts.keys.len()), (LocalPart::Included, 2));
        pretty_assertions::assert_eq!(gathered.keyed().count(), 0);
    }
}
