//! Computing again the whole-range aggregates that reach past the end of a page
//! of a query (clauses 5.7.4.4 and 6.3.10).
//!
//! Whoever computed one computes it again over the part of the range the page is
//! of: a source is asked once, for all of its entities, and this broker aggregates
//! what it holds of the entities on the page. An entity more than one part holds
//! is aggregated here from the instances of that part of the range alone, so no
//! source is asked for an aggregate of it.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    judging_methods::JudgingMethods,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, QueryScope, TemporalForwarding, forward_temporal_history},
        hub_aggregation::{entities_asked_again, render_merged_instances},
        keyed_local_parts::with_streams_past_the_page,
        merged_read::MergedRead,
    },
    whole_range_cut::WholeRangeCut,
};
use andromeda_federation::{dataset_keeping::DatasetKeeping, incomplete_answer::history_cut_short, source_reach::SourceReach};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::projection::expanded_projection::ExpandedProjection;
use andromeda_temporal::{
    instance_narrowing::InstanceNarrowing,
    merged_parts::{EntityParts, LocalPart},
    query_reading::QueryReading,
};
use std::collections::{HashMap, HashSet};

impl MergedRead<'_> {
    /// Put in the place of the aggregates of `history` that reach past the page
    /// `cut` is of what their sources compute over it, and take away the ones of
    /// the entities that are aggregated here, `held_here` having a part of some.
    ///
    /// A source that stops short of this part too, although it answered more of the
    /// range before, is named in a warning, and its aggregates are left out.
    ///
    /// # Errors
    ///
    /// The failures of [`forward_temporal_history`].
    pub(super) async fn ask_over_the_page(
        self,
        cut: &WholeRangeCut,
        held_here: &HashSet<Identifier>,
        history: &mut ForwardedHistory,
    ) -> Result<(), ProblemResponse> {
        let query = self.gathering.query;
        // clone: the set outlives the answers it is read from
        let gathered: HashSet<Identifier> = entities_asked_again(held_here, history, query.params).into_iter().collect();
        let computed_there = |entity: &TemporalHistory| cut.is_passed_by(entity) && entity.id().is_some_and(|id| !gathered.contains(id));
        let asked: Vec<Identifier> = history
            .sources
            .iter()
            .filter(|answer| !cut.ends_with(answer) && answer.entities.iter().any(computed_there))
            .filter_map(|answer| answer.registration_id.clone()) // clone: the request outlives the answers, which take what it obtains
            .collect();
        for answer in &mut history.sources {
            if !cut.ends_with(answer) {
                cut.clear(&mut answer.entities);
            }
        }
        if asked.is_empty() {
            return Ok(());
        }
        let judging = JudgingMethods::of(cut.params(), self.sources.split);
        let params = DatasetKeeping::of(cut.params(), self.sources.split).asked(judging.asked(cut.params()));
        let sources = TemporalForwarding {
            round: ForwardingRound::FollowUp {
                asked: SourceReach::Among(&asked),
            },
            ..self.sources
        };
        let answered = forward_temporal_history(sources, QueryScope::Distributed, self.gathering.target, &params, query.context, query.instance).await?;
        let mut answered = answered.map_or_default(|answered| answered.sources);
        judging.leave_out_of(&mut answered);
        for mut again in answered {
            let Some(first) = history.sources.iter_mut().find(|answer| answer.registration_id == again.registration_id) else {
                continue;
            };
            first.warnings.append(&mut again.warnings);
            if again.stops_short() {
                first.warnings.extend(again.registration_id.iter().map(history_cut_short));
                continue;
            }
            let aggregates = again.entities.into_iter().filter(|entity| entity.instances().is_none());
            put_in_place(
                &mut first.entities,
                aggregates.filter(|entity| entity.id().is_some_and(|id| !gathered.contains(id))),
            );
        }
        Ok(())
    }

    /// Aggregate over the page `cut` is of what this broker holds of the entities of
    /// `answer` among `passing`, whose aggregates it computed over the whole range,
    /// reduced to `projection`, and answer the clause 6.3.17 warnings of the ones
    /// that could not be.
    ///
    /// # Errors
    ///
    /// The failures of [`render_merged_instances`], and the classified failure of
    /// expanding the name of an aggregated Attribute.
    pub(super) async fn aggregate_over_the_page(
        self,
        cut: &WholeRangeCut,
        passing: &HashSet<Identifier>,
        projection: &ExpandedProjection,
        answer: &mut [TemporalHistory],
    ) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
        let query = self.gathering.query;
        let without_an_aggregate = |history: &&TemporalHistory| history.instant_span(query.params.timeproperty_or_default()).is_none();
        let parts: Vec<EntityParts> = answer
            .iter()
            .filter(without_an_aggregate)
            .filter_map(TemporalHistory::id)
            .filter(|entity_id| passing.contains(*entity_id))
            .map(|entity_id| EntityParts {
                entity_id: entity_id.clone(), // clone: the parts own the identifier they are read by
                local: LocalPart::Included,
                answered: Vec::new(),
                keys: Vec::new(),
            })
            .collect();
        if parts.is_empty() {
            return Ok(Vec::new());
        }
        let reading = QueryReading {
            context: query.context,
            language_targeting: query.language_targeting,
        };
        let (mut aggregated, warnings) = render_merged_instances(
            self.service,
            self.gathering.target,
            cut.params(),
            reading,
            parts,
            InstanceNarrowing::ByEachHolder,
            query.instance,
        )
        .await?;
        self.service
            .project_histories(&mut aggregated, projection, query.context)
            .await
            .with_instance(query.instance)?;
        put_in_place(answer, aggregated);
        Ok(warnings)
    }
}

/// Put each of `aggregated` in the place of the entity of `held` whose aggregates
/// it computes again, with the Attributes that have nothing on the page.
fn put_in_place(held: &mut [TemporalHistory], aggregated: impl IntoIterator<Item = TemporalHistory>) {
    // clone: the positions are read while the entities are replaced
    let positions: HashMap<Identifier, usize> = held
        .iter()
        .enumerate()
        .filter_map(|(position, entity)| Some((entity.id().cloned()?, position)))
        .collect();
    for again in aggregated {
        let first = again
            .id()
            .and_then(|entity_id| positions.get(entity_id))
            .and_then(|position| held.get_mut(*position));
        if let Some(first) = first {
            with_streams_past_the_page(first, again);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{temporal::query::cut_aggregates::put_in_place, test_history::held_aggregates};
    use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
    use sonic_rs::{Value, json};

    /// Room `number` with `attributes`, each counted over the periods given.
    fn room(number: u32, attributes: &[(&str, Value)]) -> TemporalHistory {
        let mut room = json!({"id": format!("urn:ngsi-ld:Room:{number}"), "type": "Room"});
        for (name, periods) in attributes {
            room[*name] = json!({"type": "Property", "totalCount": periods});
        }
        held_aggregates(&room)
    }

    fn aggregates(rooms: &[TemporalHistory]) -> Vec<&AggregatedTemporalEntity> {
        rooms
            .iter()
            .filter_map(|room| match room {
                TemporalHistory::Aggregates(entity) => Some(entity),
                TemporalHistory::Instances(_) => None,
            })
            .collect()
    }

    /// An entity keeps its place and the names of the Attributes that have nothing
    /// on the page, and one the answer doesn't hold joins it no more.
    #[test]
    fn an_aggregate_computed_again_takes_the_place_of_the_first() {
        let period = || json!([[1, "2026-11-06T00:00:00Z", "2026-11-06T10:00:00Z"]]);
        let mut held = [room(1, &[("level", json!([]))]), room(2, &[("level", json!([])), ("load", json!([]))])];
        put_in_place(&mut held, [room(2, &[("level", period())]), room(3, &[("level", period())])]);
        let expected = [room(1, &[("level", json!([]))]), room(2, &[("level", period()), ("load", json!([]))])];
        pretty_assertions::assert_eq!(aggregates(&held), aggregates(&expected));
    }
}
