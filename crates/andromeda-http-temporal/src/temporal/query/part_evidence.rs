//! What the sources' first answers to an aggregated query say of the parts they
//! hold, so that no part is asked for that is known already (clauses 5.7.4.4 and
//! 6.3.7).
//!
//! A source that disregards the `format` it is asked for has answered every
//! instance of the window. One asked for the latest instance of every Attribute
//! shows with it which entities it holds nothing of the `attrs` list of: a split
//! query is forwarded without the list, so its aggregates are of every Attribute.

use crate::temporal::{ProblemResponse, ResultInstanceExt, TemporalQueryParameters, query::in_effect_probes::InEffectRequest};
use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_temporal::service::TemporalService;
use std::collections::{HashMap, HashSet};

/// Which Attributes of an entity its aggregation here reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttributesRead {
    /// The ones the `attrs` list names, which the sources of the first answers
    /// were not told.
    Listed,
    /// Others too, or the ones the sources were told.
    AsAsked,
}

impl AttributesRead {
    /// The ones the aggregation of the query of `params` reads, whose sources are
    /// asked under `split`.
    ///
    /// A split query that is aggregated here carries no filter and no group key,
    /// which would read others. Periods over a window that opens nowhere are laid
    /// from the earliest instant of the entity, on whatever Attribute.
    pub(super) fn of(params: &TemporalQueryParameters, split: SplitEntities) -> AttributesRead {
        let listed = params.attrs.as_deref().is_some_and(|names| !names.is_empty());
        let laid_from_the_entity = params.aggr_period_duration.is_some() && params.window().is_ok_and(|window| window.interval.opening().is_none());
        match split {
            SplitEntities::Split if listed && !laid_from_the_entity && !params.filters_merged_entities() => AttributesRead::Listed,
            SplitEntities::Split | SplitEntities::Complete => AttributesRead::AsAsked,
        }
    }
}

/// What the latest instances of one source show of the listed Attributes.
struct LatestShown {
    /// The entities it answered none of a listed Attribute of.
    unlisted: HashSet<Identifier>,
    /// Whether it stopped short of the window, so that it may hold one that it
    /// doesn't show (clause 6.3.10).
    stops_short: bool,
}

/// What the first answers say of the parts of the sources.
#[derive(Default)]
pub(crate) struct PartEvidence {
    /// The entities a registration answered every instance of in place of its
    /// aggregates.
    whole: HashMap<Identifier, HashSet<Identifier>>,
    /// What the latest instances of a registration show; none where the list isn't
    /// all that is read, or they weren't asked for.
    latest: HashMap<Identifier, LatestShown>,
}

impl PartEvidence {
    /// The evidence of `answers`, what the sources answered the query of `params`
    /// with before anything further was asked.
    ///
    /// Under `lastN` an answer holds the last instances of its own part, which a
    /// source counts as it does, so none is taken for whole.
    pub(super) fn of(answers: &[ForwardedTemporalEntities], params: &TemporalQueryParameters) -> PartEvidence {
        let mut whole: HashMap<Identifier, HashSet<Identifier>> = HashMap::new();
        let in_full = |answer: &ForwardedTemporalEntities| !answer.stops_short() && answer.entities.iter().all(|entity| entity.instances().is_some());
        for (registration, answer) in answers.iter().filter_map(|answer| Some((answer.registration_id.as_ref()?, answer))) {
            if params.last_n.is_none() && !answer.entities.is_empty() && in_full(answer) {
                // clone: the evidence outlives the answers, which the latest instances join
                whole
                    .entry(registration.clone())
                    .or_default()
                    .extend(answer.entities.iter().filter_map(TemporalHistory::id).cloned());
            }
        }
        PartEvidence { whole, latest: HashMap::new() }
    }

    /// Note which entities `latest`, the latest instances the sources asked under
    /// `split` answered of every Attribute, shows none of the listed ones of.
    ///
    /// The instances are read wherever they lie: a source that disregards the
    /// window may hold others in it.
    ///
    /// # Errors
    ///
    /// The classified failure of expanding a name of the `attrs` list.
    pub(super) async fn note_latest(
        &mut self,
        service: &TemporalService,
        split: SplitEntities,
        query: InEffectRequest<'_>,
        latest: &[ForwardedTemporalEntities],
    ) -> Result<(), ProblemResponse> {
        match AttributesRead::of(query.params, split) {
            AttributesRead::Listed => {}
            AttributesRead::AsAsked => return Ok(()),
        }
        let mut listing = query.params.latest_in_window();
        listing.set_interval(TimeInterval::Unbounded);
        let listing = listing;
        let mut answers: HashMap<&Identifier, Vec<&ForwardedTemporalEntities>> = HashMap::new();
        for (registration, answer) in latest.iter().filter_map(|answer| Some((answer.registration_id.as_ref()?, answer))) {
            answers.entry(registration).or_default().push(answer);
        }
        for (registration, answers) in answers {
            let entities = answers.iter().flat_map(|answer| &answer.entities);
            let listed = service
                .selected_by_a_part(entities, &listing, query.context)
                .await
                .with_instance(query.instance)?;
            self.note_listed(registration, &answers, &listed);
        }
        Ok(())
    }

    /// Note that of the latest instances `registration` gave in `answers` those of
    /// the entities `listed` alone are of a listed Attribute.
    pub(super) fn note_listed(&mut self, registration: &Identifier, answers: &[&ForwardedTemporalEntities], listed: &HashSet<Identifier>) {
        let entities = answers.iter().flat_map(|answer| &answer.entities).filter_map(TemporalHistory::id);
        let shown = LatestShown {
            // clone: the evidence outlives the answers, which join the aggregates
            unlisted: entities.filter(|entity_id| !listed.contains(*entity_id)).cloned().collect(),
            stops_short: answers.iter().any(|answer| answer.stops_short()),
        };
        self.latest.insert(registration.clone(), shown); // clone: the evidence is kept by the registration that gave it
    }

    /// Whether the latest instances `answer`'s source gave of the entity
    /// `entity_id` show none of a listed Attribute.
    pub(super) fn shows_nothing_listed(&self, answer: &ForwardedTemporalEntities, entity_id: &Identifier) -> bool {
        self.latest_of(answer).is_some_and(|latest| latest.unlisted.contains(entity_id))
    }

    /// Whether `answer`'s source holds nothing of the listed Attributes of the
    /// entity `entity_id` in the window.
    pub(super) fn holds_nothing_listed(&self, answer: &ForwardedTemporalEntities, entity_id: &Identifier) -> bool {
        !answer.stops_short() && self.shows_nothing_listed(answer, entity_id) && self.latest_of(answer).is_some_and(|latest| !latest.stops_short)
    }

    /// What the latest instances of `answer`'s source show.
    fn latest_of(&self, answer: &ForwardedTemporalEntities) -> Option<&LatestShown> {
        self.latest.get(answer.registration_id.as_ref()?)
    }

    /// The registrations `answers` hold every instance of the window from, of every
    /// entity they answered.
    pub(super) fn answered_in_full<'h>(&self, answers: &'h [ForwardedTemporalEntities]) -> HashSet<&'h Identifier> {
        let in_full = |answer: &ForwardedTemporalEntities| {
            let whole = answer.registration_id.as_ref().and_then(|registration| self.whole.get(registration));
            whole.is_some_and(|whole| {
                answer
                    .entities
                    .iter()
                    .filter_map(TemporalHistory::id)
                    .all(|entity_id| whole.contains(entity_id))
            })
        };
        let open: HashSet<&Identifier> = answers
            .iter()
            .filter(|answer| !in_full(answer))
            .filter_map(|answer| answer.registration_id.as_ref())
            .collect();
        answers
            .iter()
            .filter_map(|answer| answer.registration_id.as_ref())
            .filter(|registration| !open.contains(registration))
            .collect()
    }
}
