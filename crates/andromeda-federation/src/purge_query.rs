//! Asking a source which entities a purge deletes there (clauses 4.3.6.1 and 5.6.21.4).
//!
//! A request has one `idPattern`. Where the client gives one and the registration has
//! another, a purge under either alone deletes entities the other leaves out, and the
//! source can't tell, because it doesn't know what it was registered with. So the source is
//! queried first, and the purge names the entities both patterns match by their `id`.
//!
//! A source that can't be queried to the end is sent no purge, and its registration is
//! reported. One that answers and warns that something may be missing is purged of what it
//! named, since nothing it named is wrong, and its registration is reported beside that. A
//! loop leaves nothing out: it leads back to a broker the request came through, which
//! purges what it holds itself.

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    answer_body::AnswerBody,
    answer_extent::answer_extent,
    answer_pages::AnswerPages,
    cache::Cacheability,
    entity_read::query_read,
    forwarded_query::registration_purges::RegistrationPurges,
    not_found_answer::{MissingResource, NotFoundAnswer},
    outcome::{ForwardGetOutcome, ForwardedWriteOutcome, TransportFailure},
    provision_purge::ForwardPurgeRequest,
    read_binding::{ReadIntent, read_binding_for},
    read_fan_out::ForwardedGetConditions,
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_read_warning::reports_loop,
    source_walk::{ReadPage, WalkedAnswer},
};
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    received::{ReceivedElement, ReceivedEntities},
    registration::ContextSourceRegistration,
};
use thiserror::Error;

/// Why a source's answer doesn't say which entities a purge deletes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PurgeQueryFailure {
    /// The answer isn't one, a page of it is missing, or an entity in it names no
    /// identifier.
    #[error("the context source's answer to the query for them breaks off or can't be read")]
    Broken,
    /// The answer is whole, and the source warns about it (clause 6.3.17).
    #[error("the context source warned that its answer to the query for them may leave some out")]
    Warned,
    /// The answer holds more than this broker gathers for one request.
    #[error(transparent)]
    TooLarge(ResultBudgetExceeded),
}

impl From<PurgeQueryFailure> for ForwardedWriteOutcome {
    fn from(failure: PurgeQueryFailure) -> ForwardedWriteOutcome {
        ForwardedWriteOutcome::Transport(TransportFailure::Untold(failure))
    }
}

/// The identifiers of the entities a source answers a query with.
#[derive(Default)]
struct AnsweredIds {
    /// The identifiers.
    ids: Vec<Identifier>,
    /// What the source warned of itself (clause 6.3.17).
    source_warnings: Vec<NgsiLdWarning>,
    /// What the walk of the pages warned of: that it broke off.
    warnings: Vec<NgsiLdWarning>,
    /// What the query came to where it got no answer that says which entities match.
    failure: Option<ForwardedWriteOutcome>,
}

impl AnsweredIds {
    /// A page that says nothing of the entities, because of `failure`.
    fn failed(failure: impl Into<ForwardedWriteOutcome>) -> ReadPage<AnsweredIds> {
        ReadPage::empty(Some(AnsweredIds {
            failure: Some(failure.into()),
            ..AnsweredIds::default()
        }))
    }

    /// The identifiers, and whether nothing but these is left to purge as far as the source
    /// says.
    ///
    /// # Errors
    ///
    /// Returns what the query came to where it wasn't answered to the end.
    fn told(self) -> Result<(Vec<Identifier>, AnswerExtent), ForwardedWriteOutcome> {
        match self.failure {
            Some(failure) => Err(failure),
            None if self.warnings.is_empty() => {
                let mut left_out = self.source_warnings;
                left_out.retain(|warning| !reports_loop(warning));
                Ok((self.ids, answer_extent(&left_out, &[])))
            }
            None => Err(PurgeQueryFailure::Broken.into()),
        }
    }
}

impl WalkedAnswer for AnsweredIds {
    type Element = Identifier;

    fn read(_registration: &ContextSourceRegistration, outcome: ForwardGetOutcome) -> ReadPage<AnsweredIds> {
        let response = match outcome {
            ForwardGetOutcome::Success(response) => response,
            ForwardGetOutcome::NotFound(NotFoundAnswer {
                warnings,
                missing: MissingResource::RequestedData,
            }) => {
                return ReadPage::empty(Some(AnsweredIds {
                    source_warnings: warnings,
                    ..AnsweredIds::default()
                }));
            }
            ForwardGetOutcome::NotFound(NotFoundAnswer {
                missing: MissingResource::Other,
                ..
            }) => {
                let body = AnswerBody::Absent;
                return AnsweredIds::failed(ForwardedWriteOutcome::RemoteHttpFailure { status: 404, body });
            }
            ForwardGetOutcome::ErrorStatus(status) => {
                let body = AnswerBody::Absent;
                return AnsweredIds::failed(ForwardedWriteOutcome::RemoteHttpFailure { status, body });
            }
            ForwardGetOutcome::Transport(failure) => return AnsweredIds::failed(ForwardedWriteOutcome::Transport(failure)),
            ForwardGetOutcome::LoopDetected => return AnsweredIds::failed(ForwardedWriteOutcome::LoopDetected),
        };
        let Ok(ReceivedEntities(elements)) = ReceivedEntities::from_slice(&response.body) else {
            return AnsweredIds::failed(PurgeQueryFailure::Broken);
        };
        let sent = elements.len();
        let ids = elements.into_iter().filter_map(|element| match element {
            ReceivedElement::Read(entity) => entity.id,
            ReceivedElement::Refused(refusal) => refusal.id,
        });
        let ids: Vec<Identifier> = ids.collect();
        if ids.len() < sent {
            return AnsweredIds::failed(PurgeQueryFailure::Broken);
        }
        ReadPage {
            answer: Some(AnsweredIds {
                ids,
                source_warnings: response.warnings,
                ..AnsweredIds::default()
            }),
            sent,
        }
    }

    fn elements(&mut self) -> &mut Vec<Identifier> {
        &mut self.ids
    }

    fn warnings(&mut self) -> &mut Vec<NgsiLdWarning> {
        &mut self.warnings
    }

    fn identifier(element: &Identifier) -> Option<Identifier> {
        Some(element.clone()) // clone: the walk remembers the identifier after it moves into the answer
    }

    fn absorb(&mut self, page: AnsweredIds) {
        self.source_warnings.extend(page.source_warnings);
        self.warnings.extend(page.warnings);
        self.failure = self.failure.take().or(page.failure);
    }
}

impl FederationService {
    /// What the source of `registration` answers each of the
    /// [`queries`](RegistrationPurges::queries) of `purges` with, in their order: the
    /// identifiers, and whether they are all it holds. It is asked once for those that are
    /// alike.
    ///
    /// # Errors
    ///
    /// Returns what the purge comes to at the source where it can't be told the entities.
    /// Nothing is deleted there then, whatever the other purges name.
    pub(crate) async fn purged_ids(
        &self,
        registration: &ContextSourceRegistration,
        purges: &RegistrationPurges,
        request: &ForwardPurgeRequest<'_>,
    ) -> Result<Vec<(Vec<Identifier>, AnswerExtent)>, ForwardedWriteOutcome> {
        let queries = purges.queries();
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let Some(binding) = read_binding_for(ReadIntent::Query, registration) else {
            return Err(ForwardedWriteOutcome::PurgeQueryNotAdvertised);
        };
        let conditions = ForwardedGetConditions {
            context: request.context,
            triggering: request.triggering,
            // A cached answer lacks what the source stored since.
            cacheability: Cacheability::Uncacheable,
            entity_map: request.entity_map,
            acted_on: ActedOnAnswer::NoErrorAnswer,
            pages: AnswerPages::Entities,
            named: None,
            answers: None,
            silent: None,
        };
        let budget = ResultBudget::new(self.result_limits());
        let mut answered: Vec<(Vec<Identifier>, AnswerExtent)> = Vec::with_capacity(queries.len());
        for (index, query) in queries.iter().enumerate() {
            let asked = queries.iter().take(index).position(|asked| asked == query);
            if let Some(answer) = asked.and_then(|asked| answered.get(asked)) {
                answered.push(answer.clone()); // clone: each purge takes the identifiers its pattern matches
                continue;
            }
            let (mut ids, mut whole) = (Vec::new(), AnswerExtent::InFull);
            // clone: the query is compared with those after it
            for read in query_read(registration, query.clone(), binding) {
                let walked = self.walk_source::<AnsweredIds>(registration, read, conditions, &budget).await;
                let answer = walked.map_err(PurgeQueryFailure::TooLarge)?.entry.unwrap_or_default();
                let (told, extent) = answer.told()?;
                ids.extend(told);
                if extent == AnswerExtent::InPart {
                    whole = extent;
                }
            }
            answered.push((ids, whole));
        }
        Ok(answered)
    }
}
