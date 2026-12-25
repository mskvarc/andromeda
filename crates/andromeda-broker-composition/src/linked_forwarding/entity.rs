//! The Core API half of [`LinkedForwarding`]: a Linked Entity is fetched as
//! the clause 5.7.1 retrieval of the entity, continuing the traversal from
//! it, and every source's entities are kept side by side.
//!
//! A `q` finds what a source that offers a query alone holds, and the answer has to show
//! it. Such a source is sent the clause 5.7.2 query for the one entity, which continues
//! the traversal as the retrieval does. A source is sent both where its retrieval brings a
//! part alone. What a query answers is therefore merged with what the retrievals did
//! (clause 4.5.5), as a `q` reads it.

use crate::linked_forwarding::{
    LinkedForwarding,
    linked_request,
    linked_requests::{left_unanswered, query_for, unresolved},
    traversal_parameters::traversal_continuation,
};
use andromeda_entity::{
    error::EntityError,
    port::{
        linked_target::LinkedTarget,
        split_target::{SplitTarget, TargetAnswers},
        target_coverage::TargetCoverage,
        target_reader::TargetReader,
    },
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
};
use andromeda_federation::{
    forwarded_query::client_query::ClientQuery,
    linked_entity_read::WholeEntitySources,
    outcome::ForwardedEntities,
    result_budget::ResultBudget,
    split_entities::SplitEntities,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_representation::{join_mode::JoinMode, linked_resolution_failure::LinkedResolutionFailure};
use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::parameters::EntityQueryParameters};
use async_trait::async_trait;
use futures::future::join;
use std::{
    iter::once,
    num::{NonZeroU32, NonZeroUsize},
};

/// The parameters of the forwarded retrieval, which are the traversal
/// continuation and nothing else.
fn linked_retrieval_parameters(depth: NonZeroU32, held: HeldIdentifiers<'_>) -> GetEntityParams {
    let (join, join_level, contained_by) = traversal_continuation(depth, held);
    GetEntityParams {
        join,
        join_level,
        contained_by,
        ..GetEntityParams::default()
    }
}

/// The query for the entity `id` of one of `types` alone, with the traversal
/// continuation.
///
/// The entities of an answer are the ones the query selects, so what the source resolves
/// below the entity is asked for nested in its Relationships (clause 4.5.23.2).
fn linked_query_parameters(id: &Identifier, types: &[EntityTypeName], depth: NonZeroU32, held: HeldIdentifiers<'_>) -> EntityQueryParameters {
    let (join, join_level, contained_by) = traversal_continuation(depth, held);
    EntityQueryParameters {
        join: join.map(|_| JoinMode::Inline),
        join_level,
        contained_by,
        ..query_for(once((id, types)))
    }
}

impl LinkedForwarding {
    /// What the sources of `registrations`, which offer a query alone, answer the query
    /// `parameters` for the entity `id`. Only an answer that holds the entity is kept.
    async fn queried_entity(
        &self,
        id: &Identifier,
        parameters: &EntityQueryParameters,
        registrations: Vec<ContextSourceRegistration>,
    ) -> (Vec<ForwardedEntities>, Vec<LinkedResolutionFailure>) {
        let budget = ResultBudget::new(self.federation.result_limits());
        match self.requests(SplitEntities::Complete).queried(parameters, registrations, &budget).await {
            Ok(mut answers) => {
                let failures = left_unanswered(&mut answers, |_| Some(id));
                for answer in &mut answers {
                    answer.entities.retain(|received| received.state.id() == id);
                }
                answers.retain(|answer| !answer.entities.is_empty());
                (answers, failures)
            }
            Err(error) => (Vec::new(), vec![unresolved(id, &error)]),
        }
    }
}

#[async_trait]
impl RemoteLinkedEntitySource for LinkedForwarding {
    async fn fetch_linked(
        &self,
        id: &Identifier,
        types: &[EntityTypeName],
        remaining_depth: NonZeroU32,
        held: HeldIdentifiers<'_>,
        context: &ContextSpec,
    ) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        let parameters = linked_retrieval_parameters(remaining_depth, held);
        let client_query = ClientQuery::EntityRetrieve { id, params: &parameters };
        let request = linked_request(id, client_query, context);
        let WholeEntitySources { retrieved, mut queried } = match self.federation.match_whole_entity(&self.live_target, &request, types).await {
            Ok(sources) => sources,
            Err(error) => return Ok(RemoteResolution::unreachable(id, &error)),
        };
        // A query names a type, and the registrations are matched by the identifier alone.
        if types.is_empty() {
            queried.clear();
        }
        let query = linked_query_parameters(id, types, remaining_depth, held);
        let (retrieved, (queried, unqueried)) = join(
            self.federation.forward_retrieve(&self.live_target, request, retrieved),
            // Boxed: every fetch would carry the query inline beside the retrieval.
            Box::pin(self.queried_entity(id, &query, queried)),
        )
        .await;
        let (mut answers, mut failures) = match retrieved {
            Ok(mut retrieved) => {
                let failures = left_unanswered(&mut retrieved.results, |_| Some(id));
                (retrieved.results, failures)
            }
            Err(error) => (Vec::new(), vec![unresolved(id, &error)]),
        };
        failures.extend(unqueried);
        let entities = if queried.is_empty() {
            answers.into_iter().flat_map(|answer| answer.entities).collect()
        } else {
            answers.extend(queried);
            EntityQueryService::merge_with_forwarded(Vec::new(), answers)
        };
        Ok(RemoteResolution { entities, failures })
    }

    fn concurrency(&self) -> NonZeroUsize {
        self.federation.forwarding_concurrency()
    }

    fn reaches_sources(&self) -> bool {
        self.federation.holds_registrations()
    }

    fn split_entities(&self, explicit: Option<bool>) -> SplitEntities {
        self.federation.split_entities(explicit)
    }

    fn target_limit(&self) -> NonZeroU32 {
        self.federation.result_limits().distinct_entities
    }

    async fn coverage(&self, types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        self.coverage_of_types(types).await
    }

    async fn fetch_targets(&self, targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        self.targets_of_a_filter(targets).await
    }

    async fn fetch_parts(&self, targets: &[&SplitTarget], reader: TargetReader) -> Result<TargetAnswers, EntityError> {
        self.parts_of_targets(targets, reader).await
    }
}

#[cfg(test)]
mod tests {
    use crate::linked_forwarding::entity::{linked_query_parameters, linked_retrieval_parameters};
    use andromeda_linked_retrieval::held::HeldIdentifiers;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_representation::join_mode::JoinMode;
    use indexmap::IndexSet;
    use std::num::NonZeroU32;

    fn uri(value: &str) -> Identifier {
        value.parse().expect("valid URI")
    }

    fn depth(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("positive depth")
    }

    /// The retrieval carries the traversal continuation and no other
    /// parameter: a Linked Entity is asked for whole, whatever narrowed the
    /// roots.
    #[test]
    fn the_forwarded_retrieval_carries_the_continuation_alone() {
        let asked = uri("urn:ngsi-ld:Building:3");
        let visited: IndexSet<Identifier> = [uri("urn:ngsi-ld:Building:1"), uri("urn:ngsi-ld:Building:2"), asked.clone()]
            .into_iter()
            .collect();

        let parameters = linked_retrieval_parameters(depth(3), HeldIdentifiers::new(&visited, &asked));

        pretty_assertions::assert_eq!(parameters.join, Some(JoinMode::Flat));
        pretty_assertions::assert_eq!(parameters.join_level.map(NonZeroU32::get), Some(2));
        pretty_assertions::assert_eq!(
            parameters.contained_by,
            Some(vec![uri("urn:ngsi-ld:Building:1"), uri("urn:ngsi-ld:Building:2")])
        );
        assert!(parameters.attrs.is_none() && parameters.local.is_none());
    }

    /// The query carries the continuation the retrieval does, the levels nested, so that
    /// the one entity it names is all its answer lists. The entity alone is asked for
    /// without a join.
    #[test]
    fn the_forwarded_query_names_the_entity_and_carries_the_continuation() {
        let asked = uri("urn:ngsi-ld:Building:2");
        let visited: IndexSet<Identifier> = [uri("urn:ngsi-ld:Building:1"), asked.clone()].into_iter().collect();
        let types = ["https://example.com/Building".parse().expect("a type")];

        let below = linked_query_parameters(&asked, &types, depth(3), HeldIdentifiers::new(&visited, &asked));
        pretty_assertions::assert_eq!(below.id, Some(vec![asked.clone()]));
        pretty_assertions::assert_eq!(
            below.entity_type.map(|selection| selection.to_string()),
            Some("https://example.com/Building".to_owned())
        );
        pretty_assertions::assert_eq!(below.join, Some(JoinMode::Inline));
        pretty_assertions::assert_eq!(below.join_level.map(NonZeroU32::get), Some(2));
        pretty_assertions::assert_eq!(below.contained_by, Some(vec![uri("urn:ngsi-ld:Building:1")]));

        let alone = linked_query_parameters(&asked, &types, depth(1), HeldIdentifiers::new(&visited, &asked));
        pretty_assertions::assert_eq!((alone.join, alone.join_level, alone.contained_by), (None, None, None));
    }
}
