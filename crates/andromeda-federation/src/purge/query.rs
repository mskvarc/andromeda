//! Asking a source which entities a purge deletes there (clauses 4.3.6.1 and 5.6.21.4).
//!
//! Two things keep a purge from naming its entities by what the client and the registration
//! say of them. A request has one `idPattern`: where the client gives one and the
//! registration has another, a purge under either alone deletes entities the other leaves
//! out, and the source can't tell, because it doesn't know what it was registered with. And
//! an entity that several purges delete something of may have to lose it by one request. So the
//! source is queried first, and its entities are then named by their `id`. The filters stay in
//! a purge, so an entity they no longer match by then is left alone.
//!
//! A source that can't be queried to the end is sent no purge, and its registrations are
//! reported. One that answers and warns that something may be missing is purged of what it
//! named, since nothing it named is wrong, and the registration is reported beside that. A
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
    forwarded_query::ForwardedQuery,
    not_found_answer::{MissingResource, NotFoundAnswer},
    operation_answers::hold_on,
    outcome::{ForwardGetOutcome, ForwardedWriteOutcome, TransportFailure},
    provision_purge::ForwardPurgeRequest,
    purge::{obstacle::PurgeObstacle, source_purge::SourcePurge},
    read_binding::{ReadBinding, ReadIntent, read_binding_for},
    read_fan_out::ForwardedGetConditions,
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_key::SourceKey,
    source_read_warning::reports_loop,
    source_walk::{ReadPage, WalkedAnswer},
};
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_fan_out::bounded::fan_out_ordered;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    received::{ContextualEntity, ReceivedElement, ReceivedEntities},
    registration::ContextSourceRegistration,
};
use andromeda_outbound_http::response_body::ResponseHold;
use futures::StreamExt;
use std::{mem, sync::Arc};
use thiserror::Error;
use tracing::debug;

/// Why a source's answer doesn't say which entities a purge deletes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PurgeQueryFailure {
    /// The answer isn't one, a page of it is missing, or an entity in it names no
    /// identifier or isn't of a type it was asked for.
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

/// An entity a source answered a query with.
struct AnsweredEntity {
    /// Its identifier.
    id: Identifier,
    /// The entity as the source wrote it, `None` where the model can't hold it.
    written: Option<ContextualEntity>,
}

/// The entities a source answers a query with.
#[derive(Default)]
struct AnsweredEntities {
    /// The entities.
    entities: Vec<AnsweredEntity>,
    /// The context they are written in, `None` where there is none of them.
    naming: Option<Box<ContextSpec>>,
    /// What the source warned of itself (clause 6.3.17).
    source_warnings: Vec<NgsiLdWarning>,
    /// What the walk of the pages warned of: that it broke off.
    warnings: Vec<NgsiLdWarning>,
    /// What the query came to where it got no answer that says which entities match.
    failure: Option<ForwardedWriteOutcome>,
    /// The room the entities take, as the text they are held in, in the budget of
    /// answers.
    held: Vec<ResponseHold>,
}

impl AnsweredEntities {
    /// A page that says nothing of the entities, because of `failure`.
    fn failed(failure: impl Into<ForwardedWriteOutcome>) -> ReadPage<AnsweredEntities> {
        ReadPage::empty(Some(AnsweredEntities {
            failure: Some(failure.into()),
            ..AnsweredEntities::default()
        }))
    }

    /// Whether nothing but these is left to purge, as far as the source says.
    ///
    /// # Errors
    ///
    /// Returns what the query came to where it wasn't answered to the end.
    fn extent(&mut self) -> Result<AnswerExtent, ForwardedWriteOutcome> {
        match self.failure.take() {
            Some(failure) => Err(failure),
            None if self.warnings.is_empty() => {
                self.source_warnings.retain(|warning| !reports_loop(warning));
                Ok(answer_extent(&self.source_warnings, &[]))
            }
            None => Err(PurgeQueryFailure::Broken.into()),
        }
    }
}

impl WalkedAnswer for AnsweredEntities {
    type Element = AnsweredEntity;

    fn read(_registration: &ContextSourceRegistration, outcome: ForwardGetOutcome) -> ReadPage<AnsweredEntities> {
        let response = match outcome {
            ForwardGetOutcome::Success(response) => response,
            ForwardGetOutcome::NotFound(NotFoundAnswer {
                warnings,
                missing: MissingResource::RequestedData,
            }) => {
                return ReadPage::empty(Some(AnsweredEntities {
                    source_warnings: warnings,
                    ..AnsweredEntities::default()
                }));
            }
            ForwardGetOutcome::NotFound(NotFoundAnswer {
                missing: MissingResource::Other,
                ..
            }) => {
                let body = AnswerBody::Absent;
                return AnsweredEntities::failed(ForwardedWriteOutcome::RemoteHttpFailure { status: 404, body });
            }
            ForwardGetOutcome::ErrorStatus(status) => {
                let body = AnswerBody::Absent;
                return AnsweredEntities::failed(ForwardedWriteOutcome::RemoteHttpFailure { status, body });
            }
            ForwardGetOutcome::Transport(failure) => return AnsweredEntities::failed(ForwardedWriteOutcome::Transport(failure)),
            ForwardGetOutcome::LoopDetected => return AnsweredEntities::failed(ForwardedWriteOutcome::LoopDetected),
        };
        let Ok(ReceivedEntities(elements)) = ReceivedEntities::from_slice(&response.body) else {
            return AnsweredEntities::failed(PurgeQueryFailure::Broken);
        };
        let sent = elements.len();
        let named = elements.into_iter().filter_map(|element| match element {
            ReceivedElement::Read(entity) => Some(AnsweredEntity {
                id: entity.id.clone()?, // clone: the entity keeps its own as part of what the source wrote
                written: Some(entity),
            }),
            ReceivedElement::Refused(refusal) => Some(AnsweredEntity {
                id: refusal.id?,
                written: None,
            }),
        });
        let entities: Vec<AnsweredEntity> = named.collect();
        if entities.len() < sent {
            return AnsweredEntities::failed(PurgeQueryFailure::Broken);
        }
        ReadPage {
            answer: Some(AnsweredEntities {
                entities,
                naming: Some(response.naming),
                source_warnings: response.warnings,
                held: vec![response.body.hold()],
                ..AnsweredEntities::default()
            }),
            sent,
        }
    }

    fn elements(&mut self) -> &mut Vec<AnsweredEntity> {
        &mut self.entities
    }

    fn warnings(&mut self) -> &mut Vec<NgsiLdWarning> {
        &mut self.warnings
    }

    fn identifier(element: &AnsweredEntity) -> Option<Identifier> {
        Some(element.id.clone()) // clone: the walk remembers the identifier after the entity moves into the answer
    }

    fn absorb(&mut self, page: AnsweredEntities) {
        self.naming = self.naming.take().or(page.naming);
        self.source_warnings.extend(page.source_warnings);
        self.warnings.extend(page.warnings);
        self.failure = self.failure.take().or(page.failure);
        self.held.extend(page.held);
    }
}

/// What a source answered the query for the entities of a purge with.
pub(crate) struct PurgeAnswer {
    /// The entities, each beside the types it carries, none of these where they don't matter
    /// or can't be read.
    pub(crate) entities: Vec<(Identifier, Vec<EntityTypeName>)>,
    /// Whether they are all it holds.
    pub(crate) extent: AnswerExtent,
}

/// Whether the types of the answered entities matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnsweredTypes {
    /// They do: they tell which purges name an entity beside the one that was asked about.
    Read,
    /// They don't.
    Ignored,
}

/// One query a source is asked for the entities of a purge.
struct PurgeQuery<'p, 'a> {
    /// The purge, or the first of several the query is the same for.
    purge: &'p SourcePurge<'a>,
    /// The other registrations it is the query of.
    beside: Vec<&'a ContextSourceRegistration>,
    /// How the source is asked.
    binding: ReadBinding,
    /// The query.
    query: ForwardedQuery,
    /// The entity map the source is told of (clause 5.5.14).
    map: Option<&'p Identifier>,
    /// Whether one of the purges needs the types.
    types: AnsweredTypes,
}

impl<'a> PurgeQuery<'_, 'a> {
    /// Whether the answer to this query is the one `other` would get.
    fn is_the_same_as(&self, other: &PurgeQuery<'_, '_>) -> bool {
        self.query == other.query
            && self.binding == other.binding
            && self.map == other.map
            && self.purge.is_asked_as(other.purge)
            && self.purge.is_spelled_as(other.purge)
            && SourceKey::of(self.purge.lead()) == SourceKey::of(other.purge.lead())
    }

    /// Get the answer for `other` too, which [is the same](PurgeQuery::is_the_same_as).
    fn stand_for(&mut self, other: &PurgeQuery<'_, 'a>) {
        for registration in other.purge.registrations() {
            let mut known = [self.purge.lead()].into_iter().chain(self.beside.iter().copied());
            if !known.any(|known| known.id == registration.id) {
                self.beside.push(registration);
            }
        }
        if other.types == AnsweredTypes::Read {
            self.types = AnsweredTypes::Read;
        }
    }
}

/// The queries one client purge asks its sources, each once.
#[derive(Default)]
pub(super) struct PurgeQueries<'p, 'a> {
    /// The queries.
    queries: Vec<PurgeQuery<'p, 'a>>,
}

impl<'p, 'a> PurgeQueries<'p, 'a> {
    /// Add the queries for the entities of `purges`, and say at which places their answers
    /// come.
    ///
    /// # Errors
    ///
    /// Returns [`PurgeObstacle::QueryNotAdvertised`] where a registration doesn't offer the
    /// query for its part of a purge. None is asked then.
    pub(super) fn add(
        &mut self,
        purges: &'p [SourcePurge<'a>],
        types: AnsweredTypes,
        request: &'p ForwardPurgeRequest<'_>,
    ) -> Result<Vec<usize>, PurgeObstacle> {
        let bindings = purges.iter().map(|purge| {
            let mut bindings = purge.registrations().map(|registration| read_binding_for(ReadIntent::Query, registration));
            let binding = bindings.next().flatten().filter(|_| bindings.all(|binding| binding.is_some()))?;
            // The body of a posted query needs a type, and the wildcard that stands for every
            // one asks for what the source holds itself alone (Table 5.2.33-1).
            (binding == ReadBinding::Query || purge.selection.names_types()).then_some(binding)
        });
        let bindings: Option<Vec<ReadBinding>> = bindings.collect();
        let bindings = bindings.ok_or(PurgeObstacle::QueryNotAdvertised)?;
        let places = purges.iter().zip(bindings).map(|(purge, binding)| {
            let query = PurgeQuery {
                purge,
                beside: purge.registrations().skip(1).collect(),
                binding,
                query: purge.query(),
                map: request.entity_map.location_for(&purge.lead().id),
                types,
            };
            let known = self.queries.iter().position(|known| known.is_the_same_as(&query));
            if let Some(known) = known.and_then(|known| self.queries.get_mut(known)) {
                known.stand_for(&query);
            }
            known.unwrap_or_else(|| {
                self.queries.push(query);
                self.queries.len() - 1
            })
        });
        Ok(places.collect())
    }
}

impl FederationService {
    /// What the sources answer `queries` with, in their order, or what the purges come to
    /// where one can't tell its entities.
    pub(super) async fn purge_answers(
        &self,
        queries: PurgeQueries<'_, '_>,
        request: &ForwardPurgeRequest<'_>,
    ) -> Vec<Result<Arc<PurgeAnswer>, ForwardedWriteOutcome>> {
        fan_out_ordered(queries.queries, self.csr_concurrency.get(), |query| async move {
            self.purge_answer(query, request).await.map(Arc::new)
        })
        .collect()
        .await
    }

    /// What a source answers one query with. Its limits are the query's own.
    async fn purge_answer(&self, query: PurgeQuery<'_, '_>, request: &ForwardPurgeRequest<'_>) -> Result<PurgeAnswer, ForwardedWriteOutcome> {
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
            beside: &query.beside,
        };
        let mut answer = PurgeAnswer {
            entities: Vec::new(),
            extent: AnswerExtent::InFull,
        };
        let budget = ResultBudget::new(self.result_limits());
        let registration = query.purge.lead();
        for read in query_read(registration, query.query, query.binding) {
            let walked = self.walk_source::<AnsweredEntities>(registration, read, conditions, &budget).await;
            let mut told = walked.map_err(PurgeQueryFailure::TooLarge)?.entry.unwrap_or_default();
            hold_on(mem::take(&mut told.held));
            if told.extent()? == AnswerExtent::InPart {
                answer.extent = AnswerExtent::InPart;
            }
            match query.types {
                AnsweredTypes::Read => answer.entities.extend(self.with_their_types(told).await),
                AnsweredTypes::Ignored => answer.entities.extend(told.entities.into_iter().map(|entity| (entity.id, Vec::new()))),
            }
        }
        Ok(answer)
    }

    /// The entities of `answered`, each with the types it carries.
    async fn with_their_types(&self, answered: AnsweredEntities) -> Vec<(Identifier, Vec<EntityTypeName>)> {
        let naming = answered.naming.unwrap_or_default();
        let expansion = match self.answer_expansion(&naming).await {
            Ok(expansion) => Some(expansion),
            Err(error) => {
                debug!(%error, "the types of the entities a context source answered with can't be read");
                None
            }
        };
        let mut entities = Vec::with_capacity(answered.entities.len());
        for AnsweredEntity { id, written } in answered.entities {
            let types = match (&expansion, written) {
                (Some(expansion), Some(mut written)) => match self.received_state(expansion, &mut written).await {
                    Ok(received) => received.state.types().as_slice().to_vec(),
                    Err(error) => {
                        debug!(entity = %id, %error, "the types of an entity a context source answered with can't be read");
                        Vec::new()
                    }
                },
                (Some(_) | None, _) => Vec::new(),
            };
            entities.push((id, types));
        }
        entities
    }
}
