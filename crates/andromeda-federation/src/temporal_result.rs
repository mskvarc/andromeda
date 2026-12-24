//! Deterministic merging of context-source temporal entity responses.
//!
//! Every holder's history is the entity's history in the expanded form, so
//! two holders' parts of one entity are put together as the model puts
//! histories together: instances are united, one that several answers hold
//! counting once, and an auxiliary holder fills only the instants no other
//! holder has (clauses 4.3.6.2 and 5.7.3.4), which makes an entity only
//! auxiliary holders answered for theirs whole. Two registrations may lead to
//! one holder, which then answers each of them. Clauses 5.7.3.4 and
//! 5.7.4.4 merge a source's data into the set the temporal query has already
//! narrowed, so what a source answers outside the request's window is left
//! out as it joins, as the local read leaves out its own: an instance with no
//! instant on the requested Temporal Property (clause 4.5.7), one outside the
//! interval (clause 4.11), and of an aggregate a period that is none of the
//! query's.
//! A Scope is valid until the entity's next Scope event, whichever holder has
//! it (clause 4.18), so the one in force when the interval opens stays, and it
//! is the latest any part holds. An instance this broker holds in a later version
//! that its own part of the read leaves out joins nothing either: the merge
//! settles versions before a dataset or `lastN` leaves any out (clause 4.5.5.3).
//! An attribute left with nothing is removed, and under a temporal query a
//! source's entity left with no data at all joins nothing: "if the time
//! series, for all the concerned Attributes of an Entity, does not include
//! data corresponding to the temporal query interval, then such Entity [...]
//! shall not appear in the final result set". That is asked of the entity its parts
//! make together, so one a source answers with the Scope in force when the interval
//! opens alone, which was set before it, gives the entity that Scope once another
//! part has data of it, and nothing otherwise. An entity a source answered
//! without any instance does join where the source applied a step of the query
//! that leaves out instances of the entities it selected: the entity is in the
//! result set, and what it held in the interval is no part of its
//! representation. So does one a source names in an answer that stops short of
//! the window: clause 6.3.10 limits the time range of such an answer and not
//! the entities it is of, so what this one holds in the interval lies past the
//! stop, on the pages that reach it.

use crate::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::forwarding_mode::ForwardingMode,
    temporal::{
        temporal_document::{MergeMode, TemporalDocument, held_versions::HeldVersions, window_standing::WindowStanding},
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::{
    query_error::QueryError,
    temporal::{aggregation_period::AggregationPeriod, emptied_entity::EmptiedEntity, window::TemporalWindow},
};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use indexmap::IndexMap;

/// How a holder's history joins the one gathered: an auxiliary holder
/// supplements, every other holder contributes.
const fn merge_mode(mode: ForwardingMode) -> MergeMode {
    match mode {
        ForwardingMode::Auxiliary => MergeMode::Auxiliary,
        ForwardingMode::Inclusive | ForwardingMode::Exclusive | ForwardingMode::Redirect => MergeMode::Inclusive,
    }
}

/// What an entity stands for that a source asked for `params` under `split`
/// answers and gives no data of.
///
/// A source of a split query is told neither a filter nor, where there is one,
/// the `datasetId`s. It then leaves out no instance it holds in the interval,
/// and an entity it gives none of has nothing there.
#[must_use]
pub fn emptied_at_a_source(params: &TemporalQueryParameters, split: SplitEntities) -> EmptiedEntity {
    match split {
        SplitEntities::Split if params.filters_merged_entities() => EmptiedEntity::LeftOut,
        SplitEntities::Split | SplitEntities::Complete => params.emptied_entity(),
    }
}

/// What an entity stands for that `answer` names and gives no data of, its
/// source having been asked a query under which `emptied` is what one of a whole
/// answer stands for. One of an answer that says where it stops has its data past
/// there, on another page of the response (clause 6.3.10).
fn emptied_in(answer: &ForwardedTemporalEntities, emptied: EmptiedEntity) -> EmptiedEntity {
    if answer.says_where_it_stops() { EmptiedEntity::Answered } else { emptied }
}

/// What an entity without data that is `emptied` in the answer of a source asked
/// under `split` says of the `attrs` list: a source told the list named it for the
/// list selects it, and the sources of a split query are not told it.
const fn selected_there(split: SplitEntities, emptied: EmptiedEntity) -> EmptiedEntity {
    match split {
        SplitEntities::Split => EmptiedEntity::LeftOut,
        SplitEntities::Complete => emptied,
    }
}

/// The entities of `answered`, what the sources asked for `params` under
/// `split` answered, that hold no data and the `attrs` list selects all the
/// same: a source told the list applied it before it left out their instances.
/// None of a split query, whose sources are not told it.
pub fn listed_without_data<'h>(
    answered: impl IntoIterator<Item = &'h TemporalHistory>,
    params: &TemporalQueryParameters,
    split: SplitEntities,
) -> impl Iterator<Item = &'h Identifier> {
    without_data(answered, selected_there(split, emptied_at_a_source(params, split)))
}

/// The entities of `answer` that hold no data and the `attrs` list selects all
/// the same, as [`listed_without_data`] says it of a whole answer: a source told
/// the list that stops short names only entities it selects.
pub fn listed_by_an_answer<'h>(
    answer: &'h ForwardedTemporalEntities,
    params: &TemporalQueryParameters,
    split: SplitEntities,
) -> impl Iterator<Item = &'h Identifier> {
    without_data(&answer.entities, selected_there(split, emptied_in(answer, emptied_at_a_source(params, split))))
}

/// The entities of `answered` that hold no data, where `emptied` has them in the
/// answer.
fn without_data<'h>(answered: impl IntoIterator<Item = &'h TemporalHistory>, emptied: EmptiedEntity) -> impl Iterator<Item = &'h Identifier> {
    answered
        .into_iter()
        .filter(move |entity| emptied == EmptiedEntity::Answered && !entity.holds_data())
        .filter_map(TemporalHistory::id)
}

/// What the part a source answered of an entity is narrowed to as it joins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceNarrowing<'v> {
    /// The window of the query.
    pub window: TemporalWindow,
    /// The `aggrPeriodDuration` of the query, which a period may reach past the
    /// window by a part of.
    pub duration: Option<AggregationPeriod>,
    /// What an entity stands for that a source gave no data of in a whole answer.
    /// One of an answer that stops short joins in any case.
    pub emptied: EmptiedEntity,
    /// The versions held here of the instances the sources answered, where the
    /// part read here may lack one; `None` where it lacks none.
    pub held: Option<&'v HeldVersions>,
}

impl SourceNarrowing<'_> {
    /// The narrowing of the parts the sources asked for `params` under `split`
    /// answer, where the part read here lacks no version of an instance.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the window of `params` doesn't read back,
    /// which validation has already ruled out.
    pub fn of(params: &TemporalQueryParameters, split: SplitEntities) -> Result<SourceNarrowing<'static>, QueryError> {
        Ok(SourceNarrowing {
            window: params.window()?,
            duration: params.aggr_period_duration,
            emptied: emptied_at_a_source(params, split),
            held: None,
        })
    }
}

/// Narrow a source's `entity` as `narrowing` says, and say what it has of the
/// window, as [`standing`] does.
fn in_window(entity: &mut TemporalHistory, narrowing: SourceNarrowing<'_>) -> WindowStanding {
    let standing = standing(entity, narrowing);
    entity.retain_window(narrowing.window, narrowing.duration);
    standing
}

/// The entities of `answer` whose part joins as `narrowing` says.
pub fn joining_entities<'h>(answer: &'h ForwardedTemporalEntities, narrowing: SourceNarrowing<'h>) -> impl Iterator<Item = &'h Identifier> {
    let narrowing = SourceNarrowing {
        emptied: emptied_in(answer, narrowing.emptied),
        ..narrowing
    };
    answer
        .entities
        .iter()
        .filter(move |entity| standing(entity, narrowing) == WindowStanding::Data)
        .filter_map(TemporalHistory::id)
}

/// What a source's `entity` has of the window of `narrowing`. It joins with data in
/// it, which it has all the same where it came without any and `emptied` answers it,
/// and in any case without a temporal query. With the Scope in force when the window
/// opens alone, it gives the entity that Scope where another part joins.
fn standing(entity: &TemporalHistory, narrowing: SourceNarrowing<'_>) -> WindowStanding {
    let SourceNarrowing {
        window,
        duration,
        emptied,
        held: _,
    } = narrowing;
    let kept_without_data = emptied == EmptiedEntity::Answered && !entity.holds_data();
    if !window.interval.is_bounded() || kept_without_data {
        return WindowStanding::Data;
    }
    match entity {
        TemporalHistory::Instances(document) => document.standing_in(window),
        TemporalHistory::Aggregates(aggregates) if aggregates.holds_data_within(window.interval, duration) => WindowStanding::Data,
        TemporalHistory::Aggregates(_) => WindowStanding::Nothing,
    }
}

/// What the holders of an entity have of it, before their parts are put together.
#[derive(Debug, Default)]
struct EntityParts {
    /// The part this broker holds.
    held: Option<TemporalHistory>,
    /// The parts the sources answered that join, each as its mode says.
    answered: Vec<(TemporalHistory, MergeMode)>,
    /// The Scopes in force when the window opens of those without data in it.
    scopes: Vec<TemporalDocument>,
}

impl EntityParts {
    /// Take `part`, answered by a source, joining as `mode` says or giving its Scope
    /// alone, as `standing` has it.
    fn take(&mut self, part: TemporalHistory, mode: MergeMode, standing: WindowStanding) {
        match standing {
            WindowStanding::Data => self.answered.push((part, mode)),
            WindowStanding::ScopeInForce => self.scopes.extend(part.instances().map(TemporalDocument::scope_part)),
            WindowStanding::Nothing => {}
        }
    }

    /// The entity the parts make together, the Scope events valid at some instant
    /// of the window of `narrowing`; `None` without a part that has data in it. A part
    /// whose instances all give way to versions held here joins with the types it
    /// names: its source has data of the entity in the window. An aggregate names no
    /// Scope (clause 4.5.19.0), so a Scope joins instances alone.
    fn united(self, narrowing: SourceNarrowing<'_>) -> Option<TemporalHistory> {
        let SourceNarrowing { window, held: versions, .. } = narrowing;
        let EntityParts { held, mut answered, scopes } = self;
        let lists_instances = held.iter().chain(answered.iter().map(|(part, _)| part)).any(|part| part.instances().is_some());
        let scopes = scopes.into_iter().filter(|_| lists_instances);
        answered.extend(scopes.map(|scope| (TemporalHistory::Instances(scope), MergeMode::Inclusive)));
        let is_answered = !answered.is_empty();
        let mut united = TemporalHistory::united(held, answered, versions.unwrap_or(&HeldVersions::default()), window.timeproperty)?;
        if is_answered {
            united.retain_valid_scope(window);
        }
        Some(united)
    }
}

/// Give `entity`, put together from the parts with data in `window`, the Scope in
/// force when it opens that `scope` holds, the part of a holder without data in it.
/// The latest one any part holds is in force (clause 4.18), so an older one of
/// `entity` goes. An aggregate names no Scope (clause 4.5.19.0).
pub fn join_scope_in_force(entity: &mut TemporalHistory, scope: &TemporalDocument, window: TemporalWindow) {
    entity.merge(TemporalHistory::Instances(scope.scope_part()), MergeMode::Inclusive, window.timeproperty);
    entity.retain_valid_scope(window);
}

/// The parts of `answers`, each narrowed as `narrowing` says, with how it joins and
/// what it has of the window.
fn narrowed_parts(
    answers: Vec<ForwardedTemporalEntities>,
    narrowing: SourceNarrowing<'_>,
) -> impl Iterator<Item = (TemporalHistory, MergeMode, WindowStanding)> {
    answers.into_iter().flat_map(move |answer| {
        let mode = merge_mode(answer.mode);
        let narrowing = SourceNarrowing {
            emptied: emptied_in(&answer, narrowing.emptied),
            ..narrowing
        };
        answer.entities.into_iter().map(move |mut entity| {
            let standing = in_window(&mut entity, narrowing);
            (entity, mode, standing)
        })
    })
}

/// Merge local and forwarded temporal query entities by entity identifier,
/// each source's part narrowed as `narrowing` says, the instances of each
/// ordered by the time property of its window.
#[must_use]
pub fn merge_temporal_query_results(
    local_entities: Vec<TemporalHistory>,
    remote_results: Vec<ForwardedTemporalEntities>,
    narrowing: SourceNarrowing<'_>,
) -> Vec<TemporalHistory> {
    if remote_results.is_empty() {
        return local_entities;
    }
    let mut entities: IndexMap<Identifier, EntityParts> = IndexMap::new();
    for entity in local_entities {
        // clone: the map is keyed by the identifier the history names
        if let Some(id) = entity.id().cloned() {
            entities.entry(id).or_default().held = Some(entity);
        }
    }
    for (part, mode, standing) in narrowed_parts(remote_results, narrowing) {
        // clone: as the local one's, the part keeps the identifier it is found by
        if let Some(id) = part.id().cloned() {
            entities.entry(id).or_default().take(part, mode, standing);
        }
    }
    entities.into_values().filter_map(|parts| parts.united(narrowing)).collect()
}

/// Merge remote temporal entity results for a single entity retrieval, each
/// source's part narrowed as `narrowing` says.
///
/// Returns the merged temporal entity or None if no entity found from any source.
#[must_use]
pub fn merge_temporal_retrieve_results(
    local_entity: Option<TemporalHistory>,
    remote_results: Vec<ForwardedTemporalEntities>,
    narrowing: SourceNarrowing<'_>,
) -> Option<TemporalHistory> {
    let mut parts = EntityParts {
        held: local_entity,
        ..EntityParts::default()
    };
    for (part, mode, standing) in narrowed_parts(remote_results, narrowing) {
        parts.take(part, mode, standing);
    }
    parts.united(narrowing)
}

#[cfg(test)]
mod tests;
