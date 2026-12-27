//! Each entity is expanded under the context it was read under (its own `@context` when it names one, else the forwarding context the answer is spelled in), so the histories of every holder merge by expanded name and are compacted once, under the client's context. The pages a source answered an entity in are put together here: a resumed walk answers the same entity again for the instants it did not reach, and an instance answered twice is the same instance, which the merge recognises by its `instanceId`, or by what it holds and the instant it stands at where it carries none. Two alike at two instants of the read are two instances of the source.
//!
//! An aggregate carries no IRI to expand, so it is respelled instead: each name is expanded under the context the source spelled it in and compacted under the client's.

use crate::{
    FederationService,
    forwarded_query::client_query::ClientQuery,
    operation_answers::hold_on,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    partial_page::says_where_it_stops,
    received_temporal_answer::ReceivedTemporalAnswer,
    source_answer_failure::SourceAnswerFailure,
    temporal_answer_reading::ReadTemporalEntity,
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::expansion_context::ExpansionContext};
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_expansion::entity_expansion::EntityExpansion;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_body::TemporalBody, temporal_document::MergeMode, temporal_history::TemporalHistory},
};
use indexmap::{IndexMap, map::Entry};
use std::sync::Arc;
use tracing::warn;

impl FederationService {
    /// `context` is the client's, which an aggregate is respelled in, and `query` what the sources were asked for: its Temporal Property orders the instances of one entity when the pages of its history are put together, and of an aggregate only its methods are kept, whichever a source answers.
    pub(crate) async fn answered_temporal(
        &self,
        outcome: ForwardReadOutcome<ReceivedTemporalAnswer<ReadTemporalEntity>>,
        context: &ContextSpec,
        query: ClientQuery<'_>,
    ) -> ForwardReadOutcome<ForwardedTemporalEntities> {
        let ForwardReadOutcome { results, sources } = outcome;
        let mut read = Vec::with_capacity(results.len());
        for answer in results {
            read.push(self.answered_histories(answer, context, query).await);
        }
        ForwardReadOutcome { results: read, sources }
    }

    /// The expansion under `written_in` of the history a source answers, each
    /// instance held to the values an entity may hold (clause 6.3.2).
    fn history_expansion(&self, written_in: Arc<ExpansionContext>) -> EntityExpansion<'_> {
        EntityExpansion::from_context(&self.engine, written_in).bounded_as_received(self.received_entity_values())
    }

    /// Read one source's entities into the model, the entities left out on
    /// any page, in any walk or here reported with one clause 6.3.17 warning.
    async fn answered_histories(
        &self,
        answer: ReceivedTemporalAnswer<ReadTemporalEntity>,
        context: &ContextSpec,
        query: ClientQuery<'_>,
    ) -> ForwardedTemporalEntities {
        let timeproperty = query.timeproperty();
        let ReceivedTemporalAnswer {
            registration_id,
            mode,
            naming,
            entities,
            mut warnings,
            mut dropped,
            linked_map,
            partial_pages,
            late: _,
            filtering: _,
            held,
        } = answer;
        let source = registration_id.as_ref().map_or_default(ToString::to_string);
        let mut gathered: IndexMap<Identifier, TemporalHistory> = IndexMap::with_capacity(entities.len());
        let mut client_names: Option<NameCompaction> = None;
        for ReadTemporalEntity { id, context: written_in, body } in entities {
            let history = match body {
                TemporalBody::Evolution(entity) => match self.history_expansion(written_in).temporal(entity).await {
                    Ok(mut document) => {
                        document.settle_versions(timeproperty);
                        TemporalHistory::Instances(document)
                    }
                    Err(refusal) => {
                        warn!("Context source {} returned a temporal entity that does not read: {}", source, refusal);
                        dropped.record(id);
                        continue;
                    }
                },
                TemporalBody::Aggregated(mut entity) => {
                    entity.retain_methods(|method| query.aggr_methods().contains(&method));
                    if client_names.is_none() {
                        match self.engine.compactor(context).processed_context().await {
                            Ok(processed) => client_names = Some(NameCompaction::new(processed)),
                            Err(error) => {
                                warnings.extend(
                                    registration_id
                                        .as_ref()
                                        .map(|registration| SourceAnswerFailure::AggregateContext { registration, error }.into_warning()),
                                );
                                continue;
                            }
                        }
                    }
                    let Some(names) = &client_names else {
                        continue;
                    };
                    TemporalHistory::Aggregates(self.respelled_aggregates(entity, &naming, names).await)
                }
            };
            match history.id().cloned().map(|id| gathered.entry(id)) {
                Some(Entry::Occupied(mut known)) => known.get_mut().merge(history, MergeMode::SameHolder, timeproperty),
                Some(Entry::Vacant(vacant)) => {
                    vacant.insert(history);
                }
                None => {}
            }
        }
        hold_on(held);
        warnings.extend(registration_id.as_ref().and_then(|registration| dropped.warning(registration)));
        let mut entities: Vec<TemporalHistory> = gathered.into_values().collect();
        if !says_where_it_stops(&partial_pages) {
            // An attribute without an instance continues past the instant a page was cut at, and this answer names none.
            entities.iter_mut().for_each(TemporalHistory::forget_emptied);
        }
        ForwardedTemporalEntities {
            registration_id,
            mode,
            entities,
            warnings,
            linked_map,
            partial_pages,
        }
    }

    /// A name that does not expand stays as the source spelled it, and a type the source repeats is named once.
    async fn respelled_aggregates(&self, entity: AggregatedTemporalEntity, naming: &ContextSpec, names: &NameCompaction) -> AggregatedTemporalEntity {
        let AggregatedTemporalEntity { id, type_, attrs } = entity;
        let mut respelled_types = Vec::new();
        for name in type_.into_names() {
            respelled_types.push(self.respelled_type(&name, naming, names).await.unwrap_or(name));
        }
        let mut respelled_attrs = IndexMap::with_capacity(attrs.len());
        for (name, instances) in attrs {
            let name = self.respelled_attribute(&name, naming, names).await.unwrap_or(name);
            respelled_attrs.insert(name, instances);
        }
        AggregatedTemporalEntity {
            id,
            type_: EntityTypeValue::naming(respelled_types),
            attrs: respelled_attrs,
        }
    }
}

#[cfg(test)]
mod tests;
