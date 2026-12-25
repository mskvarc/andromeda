//! Fetching the whole entities the hops of a `q` filter name at context sources
//! (clauses 4.9 and 4.5.23.1).
//!
//! A join of whole entities retrieves each Linked Entity on its own, for it to be nested
//! under the entity naming it, so it asks no source that takes a query alone. A filter
//! has to be decided on every entity a query selects, so the targets it names are asked
//! for in pages where a source takes a query, and one at a time of the others.

use crate::linked_forwarding::{
    LinkedForwarding,
    linked_requests::{LinkedRequests, TARGETS_PER_REQUEST, left_unanswered, query_for, selection_of, unresolved},
};
use andromeda_entity::{
    error::EntityError,
    port::{
        linked_target::LinkedTarget,
        target_coverage::{RegisteredSource, TargetCoverage},
    },
    query::EntityQueryService,
};
use andromeda_federation::{
    error::FederationError,
    linked_entity_read::{LinkedEntityBinding, by_source},
    outcome::ForwardedEntities,
    query_forwarding_error::QueryForwardingError,
    result_budget::ResultBudget,
    split_entities::SplitEntities,
};
use andromeda_linked_retrieval::source::RemoteResolution;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, info::RegistrationInfo},
    registration_matching::entity_specification::EntitySpecification,
};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use andromeda_registration::error::RegistrationError;
use futures::{
    StreamExt,
    TryStreamExt,
    future::{try_join, try_join_all},
    stream,
};
use tracing::warn;

/// What the sources answered of a page of targets, or of one of them.
#[derive(Default)]
struct PageAnswers {
    /// The answers.
    answers: Vec<ForwardedEntities>,
    /// What they left unanswered.
    failures: Vec<LinkedResolutionFailure>,
}

impl PageAnswers {
    /// Add what `others` hold, one after another.
    fn joined(mut self, others: impl IntoIterator<Item = PageAnswers>) -> PageAnswers {
        for PageAnswers { answers, failures } in others {
            self.answers.extend(answers);
            self.failures.extend(failures);
        }
        self
    }
}

impl LinkedForwarding {
    /// What the registrations whose sources a linked entity of one of `types` is read
    /// from register: those clause 5.12 matches by type that serve a query or the
    /// retrieval of an entity, the auxiliary ones apart, since they never supply a
    /// missing entity (clause 4.3.6.2).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::StoreSaturated`] and
    /// [`EntityError::StoreUnavailable`] when the registrations cannot be read.
    pub(super) async fn coverage_of_types(&self, types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        let budget = ResultBudget::new(self.federation.result_limits());
        let query = EntityQueryParameters {
            entity_type: selection_of(types.iter()),
            ..EntityQueryParameters::default()
        };
        // What a registration covers is the same however Entities are held, and
        // the query of types carries no filter the two readings differ in.
        match self.requests(SplitEntities::Complete).matched(&query, &budget).await {
            Ok(phases) => Ok(TargetCoverage {
                holding: registered_by(phases.primary),
                supplementing: registered_by(phases.auxiliary),
            }),
            Err(error) => unanswered(error).map(|()| TargetCoverage::default()),
        }
    }

    /// Fetch `targets` whole, each merged from every source answering a part
    /// of it, under one budget for the call (clause 4.12).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the sources answer more than
    /// the budget admits, and [`EntityError::Persistence`] when the
    /// registrations cannot be read. A source that cannot be reached leaves its
    /// targets out and is reported.
    pub(super) async fn targets_of_a_filter(&self, targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        let budget = ResultBudget::new(self.federation.result_limits());
        let requests = self.requests(SplitEntities::Complete);
        // Collected, since a stream that maps borrowed pages itself is not `Send`.
        let asked: Vec<_> = targets
            .chunks(TARGETS_PER_REQUEST)
            .map(|page| page_of_targets(&requests, page, &budget))
            .collect();
        let pages: Vec<PageAnswers> = stream::iter(asked)
            .buffered(self.federation.forwarding_concurrency().get())
            .try_collect()
            .await?;
        let PageAnswers { answers, failures } = PageAnswers::default().joined(pages);
        Ok(RemoteResolution {
            entities: EntityQueryService::merge_with_forwarded(Vec::new(), answers),
            failures,
        })
    }
}

/// Ask every source covering one of the targets of `page` for them, by the requests
/// `requests` sends.
async fn page_of_targets(requests: &LinkedRequests<'_>, page: &[LinkedTarget], budget: &ResultBudget) -> Result<PageAnswers, EntityError> {
    let query = query_for(page.iter().map(|target| (&target.id, target.types.as_slice())));
    // Clause 4.3.6.2: an auxiliary context source only supplements an entity
    // that already exists, never supplies a missing one.
    let mut registrations = match requests.matched(&query, budget).await {
        Ok(matched) => matched.primary,
        Err(error) => return unanswered(error).map(|()| PageAnswers::default()),
    };
    let takes_no_query = |registration: &mut ContextSourceRegistration| LinkedEntityBinding::of(registration) == Some(LinkedEntityBinding::Retrieval);
    let retrieved: Vec<ContextSourceRegistration> = registrations.extract_if(.., takes_no_query).collect();
    let retrievals = page.iter().flat_map(|target| {
        let covering = retrieved.iter().filter(|registration| covers(&registration.coverage.information, target));
        let sources = by_source(covering.cloned().collect()); // clone: one retrieval for each target of the registration
        sources.map(move |registrations| retrieved_target(requests, target, registrations, budget))
    });
    let queried = async {
        match requests.queried(&query, registrations, budget).await {
            Ok(mut answers) => Ok(PageAnswers {
                failures: left_unanswered(&mut answers, |answer| {
                    let asked_of = page.iter().find(|target| covers(&answer.information, target));
                    asked_of.or_else(|| page.first()).map(|target| &target.id)
                }),
                answers,
            }),
            Err(error) => unanswered(error).map(|()| PageAnswers::default()),
        }
    };
    let (queried, retrieved) = try_join(queried, try_join_all(retrievals)).await?;
    Ok(queried.joined(retrieved))
}

/// Retrieve `target` from the source `registrations` lead to.
///
/// # Errors
///
/// Returns [`EntityError::LinkedTargets`] once the sources answered more than `budget`
/// admits.
async fn retrieved_target(
    requests: &LinkedRequests<'_>,
    target: &LinkedTarget,
    registrations: Vec<ContextSourceRegistration>,
    budget: &ResultBudget,
) -> Result<PageAnswers, EntityError> {
    match requests.retrieved(&target.id, &target.types, registrations, budget).await {
        Ok(mut retrieved) => Ok(PageAnswers {
            failures: retrieved.left_unanswered(&target.id),
            answers: retrieved.answers,
        }),
        Err(QueryForwardingError::TooManyResults(exceeded)) => Err(exceeded.into()),
        Err(error @ (QueryForwardingError::Federation(_) | QueryForwardingError::TooManyInstances(_))) => Ok(PageAnswers {
            answers: Vec::new(),
            failures: vec![unresolved(&target.id, &error)],
        }),
    }
}

/// Whether one of `blocks` registers `target` (clause 5.12).
fn covers(blocks: &[RegistrationInfo], target: &LinkedTarget) -> bool {
    let wanted = EntitySpecification::of_entity(&target.types, &target.id);
    blocks.iter().any(|block| wanted.matches_entity_axis(block))
}

/// The sources of `registrations`, with what each is registered for.
fn registered_by(registrations: Vec<ContextSourceRegistration>) -> Vec<RegisteredSource> {
    let registered = registrations.into_iter().map(|registration| RegisteredSource {
        registration: registration.id,
        information: registration.coverage.information,
    });
    registered.collect()
}

/// What targets no source answered for `error` come to: the failure of the request when
/// it is this broker's own or its budget's, and targets nobody holds otherwise.
///
/// A broker whose own registration store cannot be read does not know which
/// sources exist, so going on without them would hide every one unsaid.
pub(super) fn unanswered(error: QueryForwardingError) -> Result<(), EntityError> {
    match error {
        QueryForwardingError::TooManyResults(exceeded) => Err(exceeded.into()),
        QueryForwardingError::Federation(FederationError::Registration(RegistrationError::StoreSaturated)) => Err(EntityError::StoreSaturated),
        QueryForwardingError::Federation(FederationError::Registration(RegistrationError::StoreUnavailable)) => Err(EntityError::StoreUnavailable),
        error @ (QueryForwardingError::Federation(_) | QueryForwardingError::TooManyInstances(_)) => {
            warn!(%error, "the entities a q filter names could not be asked of the context sources");
            Ok(())
        }
    }
}
