//! Fetching the parts context sources hold of the split entities a `q` filter or a
//! join names (clauses 4.3.6.7, 4.5.23.1 and 5.7.2.4).
//!
//! They are asked for in pages, as whole entities are, and each page goes through
//! the two phases of a query (clause 4.3.6.2): the auxiliary sources are asked
//! once the others have answered. Which source is asked for which target, and what an
//! answer says of whom, is the page's to say.
//!
//! A filter that needs more than one request gathers is refused, so its pages share
//! one budget. A join shows what it could resolve (clause 4.5.23). Each of its pages
//! has a budget of its own, and names no more targets than that admits, so a join
//! over many entities is answered whole. A page that comes to more all the same is
//! reported, once, and leaves the parts of the other pages standing.

use crate::linked_forwarding::{
    LinkedForwarding,
    filter_targets::unanswered,
    linked_requests::{LinkedRequests, TARGETS_PER_REQUEST, left_unanswered, query_for, unresolved},
};
use andromeda_entity::{
    error::EntityError,
    port::{
        split_page::{PartRetrieval, PartsRequest, SplitPage},
        split_target::{SplitTarget, TargetAnswers},
        target_reader::TargetReader,
    },
};
use andromeda_federation::{
    linked_entity_read::by_source,
    query_forwarding_error::QueryForwardingError,
    result_budget::{ResultBudget, ResultBudgetExceeded},
    split_entities::SplitEntities,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use futures::{
    StreamExt,
    TryStreamExt,
    future::{join, join_all},
    stream,
};

/// How one page of targets is read.
#[derive(Clone, Copy)]
struct PageReading<'p> {
    /// What the targets are read for.
    reader: TargetReader,
    /// Sends the requests.
    requests: &'p LinkedRequests<'p>,
    /// What the answers may come to.
    budget: &'p ResultBudget,
}

/// What retrieving one target from one source came to.
struct RetrievedPart {
    /// What the source answered.
    answers: TargetAnswers,
    /// The budget of the page the retrieval passed, which is reported once for the page.
    exceeded: Option<ResultBudgetExceeded>,
}

impl LinkedForwarding {
    /// Fetch the parts the sources hold of `targets` for `reader`.
    ///
    /// # Errors
    ///
    /// Returns, for a filter alone, [`EntityError::LinkedTargets`] when the sources
    /// answer more than the budget admits, and the store's failure when the
    /// registrations cannot be read. A source that cannot be reached leaves its
    /// parts out and is reported.
    pub(super) async fn parts_of_targets(&self, targets: &[&SplitTarget], reader: TargetReader) -> Result<TargetAnswers, EntityError> {
        let limits = self.federation.result_limits();
        let requests = self.requests(SplitEntities::Split);
        let shared = ResultBudget::new(limits);
        let admitted = usize::try_from(limits.distinct_entities.get()).unwrap_or(usize::MAX);
        let (size, own): (usize, Vec<ResultBudget>) = match reader {
            TargetReader::Filter => (TARGETS_PER_REQUEST, Vec::new()),
            TargetReader::Join => {
                let size = TARGETS_PER_REQUEST.min(admitted);
                (size, targets.chunks(size).map(|_| ResultBudget::new(limits)).collect())
            }
        };
        // Collected, since a stream that maps borrowed pages itself is not `Send`.
        let asked: Vec<_> = targets
            .chunks(size)
            .enumerate()
            .map(|(place, page)| {
                let reading = PageReading {
                    reader,
                    requests: &requests,
                    budget: own.get(place).unwrap_or(&shared),
                };
                reading.page(SplitPage::new(page))
            })
            .collect();
        let pages: Vec<TargetAnswers> = stream::iter(asked)
            .buffered(self.federation.forwarding_concurrency().get())
            .try_collect()
            .await?;
        Ok(TargetAnswers::default().joined(pages))
    }
}

impl PageReading<'_> {
    /// Ask the sources for their parts of the targets of `page`.
    async fn page(self, page: SplitPage<'_>) -> Result<TargetAnswers, EntityError> {
        // Both phases match the same registrations, so they are read once.
        let phases = match self.requests.matched(&parts_query(page.targets()), self.budget).await {
            Ok(phases) => phases,
            Err(error) => return self.unread(page.targets(), error),
        };
        let held = self.parts(page.asked_of_holders(phases.primary)).await?;
        let supplements = page.asked_of_supplements(phases.auxiliary, &held.parts);
        let supplements = self.parts(supplements).await?;
        Ok(held.joined([supplements]))
    }

    /// What the sources answer `request` with, nothing where it asks nothing.
    async fn parts(self, mut request: PartsRequest<'_>) -> Result<TargetAnswers, EntityError> {
        if request.targets().is_empty() {
            return Ok(TargetAnswers::default());
        }
        let query = parts_query(request.targets());
        let (by_query, by_retrieval) = (request.take_queried(), request.take_retrieved());
        let retrievals = by_retrieval.into_iter().flat_map(|PartRetrieval { target, registrations }| {
            let request = &request;
            by_source(registrations).map(move |registrations| self.retrieved_part(request, target, registrations))
        });
        let queried = self.requests.queried(&query, by_query, self.budget);
        let (queried, retrieved) = join(queried, join_all(retrievals)).await;
        let mut unread: Option<QueryForwardingError> = None;
        let mut answers = match queried {
            Ok(mut answers) => TargetAnswers {
                parts: request.queried(Some(&mut answers)),
                failures: left_unanswered(&mut answers, |answer| request.first_asked_of(answer)),
            },
            Err(error) => {
                unread = Some(error);
                TargetAnswers {
                    parts: request.queried(None),
                    failures: Vec::new(),
                }
            }
        };
        let mut exceeded: Option<ResultBudgetExceeded> = None;
        for retrieved in retrieved {
            answers = answers.joined([retrieved.answers]);
            exceeded = exceeded.or(retrieved.exceeded);
        }
        match unread_for(unread, exceeded) {
            Some(error) => Ok(answers.joined([self.unread(request.targets(), error)?])),
            None => Ok(answers),
        }
    }

    /// What the source `registrations` lead to answers of `target`, a target of `request`
    /// retrieved by the types it is known by.
    async fn retrieved_part<'t>(self, request: &PartsRequest<'t>, target: &'t SplitTarget, registrations: Vec<ContextSourceRegistration>) -> RetrievedPart {
        let asked: Vec<Identifier> = registrations.iter().map(|registration| registration.id.clone()).collect(); // clone: the answers are read by the registrations handed over
        let retrieved = self.requests.retrieved(&target.id, &target.types, registrations, self.budget).await;
        let (failures, exceeded) = match retrieved {
            Ok(mut retrieved) => {
                return RetrievedPart {
                    answers: TargetAnswers {
                        parts: request.retrieved(target, &asked, Some(&mut retrieved.answers)),
                        failures: retrieved.left_unanswered(&target.id),
                    },
                    exceeded: None,
                };
            }
            Err(QueryForwardingError::TooManyResults(exceeded)) => (Vec::new(), Some(exceeded)),
            Err(error @ (QueryForwardingError::Federation(_) | QueryForwardingError::TooManyInstances(_))) => (vec![unresolved(&target.id, &error)], None),
        };
        RetrievedPart {
            answers: TargetAnswers {
                parts: request.retrieved(target, &asked, None),
                failures,
            },
            exceeded,
        }
    }

    /// What `targets` that could not be read for `error` come to: a filter is not
    /// decided without them where the failure is this broker's own or the budget's, and
    /// a join reports the first for all of them.
    fn unread(self, targets: &[&SplitTarget], error: QueryForwardingError) -> Result<TargetAnswers, EntityError> {
        let failures = match self.reader {
            TargetReader::Filter => unanswered(error).map(|()| Vec::new())?,
            TargetReader::Join => targets.first().map(|first| unresolved(&first.id, &error)).into_iter().collect(),
        };
        Ok(TargetAnswers { parts: Vec::new(), failures })
    }
}

/// Why a page was not read as a whole, `None` where it was: `queried`, the failure of its
/// query, or the budget its retrievals `exceeded`. The budget goes first, since a filter is
/// refused for it whatever became of the query.
pub(super) fn unread_for(queried: Option<QueryForwardingError>, exceeded: Option<ResultBudgetExceeded>) -> Option<QueryForwardingError> {
    exceeded.map(QueryForwardingError::from).or(queried)
}

/// The query naming `targets`, of any of their types.
fn parts_query(targets: &[&SplitTarget]) -> EntityQueryParameters {
    query_for(targets.iter().map(|target| (&target.id, target.types.as_slice())))
}
