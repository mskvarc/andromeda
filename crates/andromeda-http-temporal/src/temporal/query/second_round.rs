//! What a distributed aggregated query asks its sources for in a second round,
//! and which entities it aggregates here for it (clause 5.7.4.4).
//!
//! An entity is aggregated here when more than one part of it holds what the
//! query reads, when a source holds it and did not aggregate it, or when its
//! aggregates say too little of a requested Attribute to judge it. The sources are
//! asked for the instances of the window of those entities, and of the Attributes
//! the `attrs` list names alone where nothing else is read. A part that holds none of
//! them has nothing to be asked for, however long its history is, and joins the
//! entity with the types it names. Nor is one asked for that its source answered in
//! full, having disregarded the representation.
//!
//! An entity its source answers nothing of in that round, although it showed that
//! it holds it, stays in the answer without an instance of that part.

use crate::temporal::{
    ProblemResponse,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        part_evidence::AttributesRead,
    },
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{dataset_selector::DatasetFilter, temporal::scope_standing::ScopeStanding};
use andromeda_temporal::dataset_narrowing::named_instances;
use std::collections::{HashMap, HashSet};

/// The parts of one entity, counted.
#[derive(Default)]
struct PartCount {
    /// Every part, this broker's own among them.
    held: usize,
    /// Those that may hold something the query reads.
    read: usize,
    /// Whether a source holds one it did not aggregate.
    unaggregated: bool,
    /// Whether a source has instances of one that is read and did not answer
    /// them.
    unanswered: bool,
}

/// The entities aggregated here, and those of them the sources are asked for.
pub(super) struct SecondRound<'h> {
    /// What the sources answered.
    history: &'h ForwardedHistory,
    /// The entities aggregated here.
    entities: HashSet<Identifier>,
    /// The ones among them a source holds instances of that it did not answer.
    asked: HashSet<Identifier>,
    /// The ones among them this broker refuses to aggregate its own part of.
    refused: HashSet<Identifier>,
}

impl<'h> SecondRound<'h> {
    /// The round that follows `history`, the first answers to the query of
    /// `params`. `held` names the entities the local read selected a part of, and
    /// `refused` those of them it refuses to aggregate alone.
    ///
    /// The parts are counted by holder: this broker's read and each source's
    /// answer count as one part each, however many pages they took.
    pub(super) fn of(
        held: &HashSet<Identifier>,
        refused: HashSet<Identifier>,
        history: &'h ForwardedHistory,
        params: &TemporalQueryParameters,
    ) -> SecondRound<'h> {
        let left_open = left_open(history, params);
        let in_full = history.evidence.answered_in_full(&history.sources);
        let mut counts: HashMap<&Identifier, PartCount> = HashMap::new();
        for entity_id in held {
            let count = counts.entry(entity_id).or_default();
            count.held += 1;
            count.read += 1;
        }
        for source in &history.sources {
            let mut counted: HashSet<&Identifier> = HashSet::new();
            for (entity_id, entity) in source.entities.iter().filter_map(|entity| Some((entity.id()?, entity))) {
                let count = counts.entry(entity_id).or_default();
                count.unaggregated |= entity.instances().is_some();
                if counted.insert(entity_id) {
                    count.held += 1;
                    if left_open.contains(entity_id) || !history.evidence.holds_nothing_listed(source, entity_id) {
                        count.read += 1;
                        count.unanswered |= source.registration_id.as_ref().is_none_or(|registration| !in_full.contains(registration));
                    }
                }
            }
        }
        let aggregated_here = |entity_id: &Identifier, count: &PartCount| {
            let judged_with_the_others = refused.contains(entity_id) && count.held > 1;
            left_open.contains(entity_id) || count.read > 1 || (count.read > 0 && (count.unaggregated || judged_with_the_others))
        };
        // clone: the sets outlive the answers they are read from
        let mut entities: HashSet<Identifier> = left_open.iter().map(|entity_id| Identifier::clone(entity_id)).collect();
        let mut asked = entities.clone();
        for (entity_id, count) in counts.into_iter().filter(|(entity_id, count)| aggregated_here(entity_id, count)) {
            entities.insert(entity_id.clone());
            if count.unanswered {
                asked.insert(entity_id.clone());
            }
        }
        SecondRound {
            history,
            entities,
            asked,
            refused,
        }
    }

    /// The entities aggregated here.
    pub(super) fn into_entities(self) -> HashSet<Identifier> {
        self.entities
    }

    /// Take out the entities `off_the_page` says are on another page, and name them.
    pub(super) fn leave_out(&mut self, off_the_page: impl Fn(&Identifier) -> bool) -> Vec<Identifier> {
        self.asked.retain(|entity_id| !off_the_page(entity_id));
        self.entities.extract_if(|entity_id| off_the_page(entity_id)).collect()
    }

    /// Ask the sources for the instances that are still theirs, and answer the
    /// documents of each entity aggregated here, with the clause 6.3.17 warnings of
    /// asking. The registrations whose source gave no first answer are not asked.
    ///
    /// # Errors
    ///
    /// The failures of [`forward_temporal_history`].
    pub(super) async fn gather(
        self,
        sources: TemporalForwarding<'_>,
        request: GatheringRequest<'_>,
    ) -> Result<(Vec<(Identifier, Vec<TemporalDocument>)>, Vec<NgsiLdWarning>), ProblemResponse> {
        let regathered = self.regather(sources, request).await?;
        let known = self.known_documents(&regathered, AttributesRead::of(request.query.params, sources.split));
        let Regathered {
            documents,
            warnings,
            failing: _,
        } = regathered;
        let documents = documents.into_iter().chain(known);
        let mut parts = parts_by_entity(documents);
        let given: HashSet<Identifier> = parts.iter().map(|(entity_id, _)| entity_id.clone()).collect(); // clone: the parts own their identifiers
        let SecondRound { entities, refused, .. } = self;
        // The part held here is judged alone where no source gave another.
        let alone = refused
            .into_iter()
            .filter(|entity_id| entities.contains(entity_id) && !given.contains(entity_id));
        parts.extend(alone.map(|entity_id| (entity_id, Vec::new())));
        Ok((parts, warnings))
    }

    /// The documents of the entities aggregated here that the first answers hold
    /// already: all instances of a source that answered them in place of its
    /// aggregates, and the latest ones of a part without a listed Attribute, which
    /// give the entity its types.
    ///
    /// Where the listed Attributes alone were asked for, as `read` says, an entity
    /// `regathered` has nothing of stands without an instance: its source showed a part
    /// of it. One whose source failed that request may have some, so it does not.
    fn known_documents(&self, regathered: &Regathered, read: AttributesRead) -> Vec<TemporalDocument> {
        let in_full = self.history.evidence.answered_in_full(&self.history.sources);
        let named: HashSet<&Identifier> = regathered.documents.iter().filter_map(TemporalDocument::id).collect();
        let mut known = Vec::new();
        for source in &self.history.sources {
            let whole = source.registration_id.as_ref().is_some_and(|registration| in_full.contains(registration));
            let failed = source
                .registration_id
                .as_ref()
                .is_some_and(|registration| regathered.failing.contains(registration));
            for document in source.entities.iter().filter_map(TemporalHistory::instances) {
                let Some(entity_id) = document.id().filter(|entity_id| self.entities.contains(*entity_id)) else {
                    continue;
                };
                if whole || self.history.evidence.shows_nothing_listed(source, entity_id) {
                    known.push(document.clone()); // clone: the answers stay with the history the merge reads
                } else if read == AttributesRead::Listed && !failed && !named.contains(entity_id) {
                    let mut without_an_instance = document.clone(); // clone: the answer keeps the instances this copy loses
                    without_an_instance.retain_attributes(|_| false);
                    known.push(without_an_instance);
                }
            }
        }
        known
    }

    /// Ask the sources for every instance of the window of the entities that are
    /// asked for, and the clause 6.3.17 warnings of that.
    ///
    /// # Errors
    ///
    /// The failures of [`forward_temporal_history`].
    async fn regather(&self, sources: TemporalForwarding<'_>, request: GatheringRequest<'_>) -> Result<Regathered, ProblemResponse> {
        if self.asked.is_empty() {
            return Ok(Regathered::default());
        }
        let GatheringRequest { target, query } = request;
        let (mut params, split) = second_query(query.params, sources.split);
        let mut asked: Vec<Identifier> = self.asked.iter().cloned().collect();
        asked.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        params.select_only(asked);
        let params = params;
        let in_full = self.history.evidence.answered_in_full(&self.history.sources);
        let not_asked: Vec<Identifier> = self.history.failing.iter().chain(in_full).cloned().collect();
        let sources = TemporalForwarding {
            split,
            reach: HistoryReach::Complete(ScopeStanding::LeftOut),
            round: ForwardingRound::FollowUp {
                asked: SourceReach::Excluding(&not_asked),
            },
            ..sources
        };
        let answered = forward_temporal_history(sources, QueryScope::Distributed, target, &params, query.context, query.instance).await?;
        let Some(answered) = answered else {
            return Ok(Regathered::default());
        };
        Ok(Regathered {
            warnings: collect_temporal_warnings(&answered.sources),
            documents: asked_documents(answered.sources, &self.asked).collect(),
            failing: answered.failing,
        })
    }
}

/// What the sources are asked in the second round in place of the query of `params`,
/// and the `splitEntities` mode they are asked under, given the one of the first.
///
/// The entities are selected by now, so where the list is all that is read the
/// sources are told it, as those of a query without split entities are. Any other
/// split query is asked without its `attrs`, for the instances of the datasets it
/// names alone.
fn second_query(params: &TemporalQueryParameters, split: SplitEntities) -> (TemporalQueryParameters, SplitEntities) {
    // clone: the second round asks the client's query of some of its entities alone
    match (AttributesRead::of(params, split), split) {
        (AttributesRead::Listed, SplitEntities::Split | SplitEntities::Complete) => (params.clone(), SplitEntities::Complete),
        (AttributesRead::AsAsked, SplitEntities::Split) if params.names_datasets() => (params.without_attribute_list(), split),
        (AttributesRead::AsAsked, SplitEntities::Split | SplitEntities::Complete) => (params.clone(), split),
    }
}

/// What the sources answered in the second round.
#[derive(Default)]
struct Regathered {
    /// The documents of the entities they were asked for.
    documents: Vec<TemporalDocument>,
    /// The clause 6.3.17 warnings of asking.
    warnings: Vec<NgsiLdWarning>,
    /// The registrations whose source gave no answer.
    failing: Vec<Identifier>,
}

/// The entities of `history` whose aggregates leave a requested Attribute of the
/// query of `params` unjudged, or say nothing of although the source did not stop
/// short of the instance of a dataset `params` names that shows it.
fn left_open<'h>(history: &'h ForwardedHistory, params: &TemporalQueryParameters) -> HashSet<&'h Identifier> {
    let cut = entities_cut_short(&history.sources);
    let shown_apart = of_named_datasets(&history.past_the_cut, params)
        .filter_map(TemporalDocument::id)
        .filter(|entity_id| !cut.contains(*entity_id));
    history.unjudged.iter().chain(shown_apart).collect()
}

/// The entities of `sources` an answer that stopped short of the window holds.
pub(super) fn entities_cut_short(sources: &[ForwardedTemporalEntities]) -> HashSet<&Identifier> {
    sources
        .iter()
        .filter(|source| source.stops_short())
        .flat_map(|source| source.entities.iter().filter_map(TemporalHistory::id))
        .collect()
}

/// The documents of `latest` that hold an instance of a dataset `params` names,
/// or of any when it names none.
pub(super) fn of_named_datasets<'h>(latest: &'h [TemporalHistory], params: &TemporalQueryParameters) -> impl Iterator<Item = &'h TemporalDocument> {
    let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
    latest
        .iter()
        .filter_map(TemporalHistory::instances)
        .filter(move |document| named_instances(document, &datasets).next().is_some())
}

/// The instance documents `sources` answered of the entities of `asked_for`. A source may answer entities it was not
/// asked for; only the entities asked again are aggregated here, so nothing joins the response the
/// client's own query did not select.
fn asked_documents(sources: Vec<ForwardedTemporalEntities>, asked_for: &HashSet<Identifier>) -> impl Iterator<Item = TemporalDocument> {
    sources
        .into_iter()
        .flat_map(|source| source.entities)
        .filter_map(TemporalHistory::into_instances)
        .filter(move |document| document.id().is_some_and(|entity_id| asked_for.contains(entity_id)))
}

/// The instance documents of `documents` gathered by the entity they belong
/// to, ordered by identifier, each entity's documents in the order they came.
pub(super) fn parts_by_entity(documents: impl Iterator<Item = TemporalDocument>) -> Vec<(Identifier, Vec<TemporalDocument>)> {
    // clone: the id cannot stay borrowed from the document once the document moves into the tuple
    let mut named: Vec<(Identifier, TemporalDocument)> = documents
        .filter_map(|document| document.id().cloned().map(|entity_id| (entity_id, document)))
        .collect();
    named.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
    let named = named;
    let mut parts: Vec<(Identifier, Vec<TemporalDocument>)> = Vec::new();
    for (entity_id, document) in named {
        match parts.last_mut() {
            Some((held, documents)) if *held == entity_id => documents.push(document),
            Some(_) | None => parts.push((entity_id, vec![document])),
        }
    }
    parts
}

#[cfg(test)]
mod tests;
