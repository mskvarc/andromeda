//! Walking every page of a context source's answer to a forwarded query
//! (clauses 4.3.6.7, 5.5.9.1, 5.7.2.4 and 6.3.10).
//!
//! Clause 5.7.2.4 makes a federated query's result the merge of the local
//! entities with every matching source's Entity Array, paginated afterwards
//! (clause 5.5.9), and clause 4.3.6.7 asks for "a broad request to each
//! registered Context Source" so that the pagination is consistent. A source
//! answers in pages of its own, so one forwarded query is a sequence of
//! exchanges: the first request, then each page its `Link rel="next"` points
//! at, until a page carries no such pointer. Clause 5.5.9.1 is explicit that
//! the pointer, not the size of the page, is what says the answer ended: "the
//! number of Elements retrieved per page can be lower than L". A temporal
//! source that stopped short leaves out of a page every entity without an
//! instance before that, so even an empty page can point at one that holds
//! some.
//!
//! Each page is a forwarded request of its own, so the registration's clause
//! 5.2.34 `timeout` applies per page and every page is recorded on its health
//! members. A page that fails, and a pointer that cannot be followed, end the
//! walk with what was gathered so far and a clause 6.3.17 warning, exactly as a
//! source failing its first page contributes only its warning. What bounds the
//! walk is the request's [`ResultBudget`], which every walk of the request
//! shares: once the sources together have answered more distinct entities, or
//! sent more elements, than it allows, the query is refused with
//! `TooManyResults`. The entities a walk keeps per source only end that walk;
//! the budget tells one entity several sources answer from several entities.
//!
//! The answer to a retrieval holds one entity, and a page of it that names where it
//! stopped is read on by the window that is left, not by its pointer
//! ([`AnswerPages`]).
//!
//! The POST binding of clause 6.23 carries its query in the body, so a source
//! can hand back no pointer a client could dereference to the next page; that
//! walk asks for successive pages by `offset` (clause 6.3.10) and ends on the
//! first empty one, or on a 404 that says nothing is left (clause 6.3.17).
//!
//! A query for Linked Entities names each of them, so its walk ends on the page that
//! completes them, whatever that page points at.
//!
//! A Query Entities answer and a Query Temporal Evolution of Entities answer
//! are both an Entity Array a source pages the same way (clauses 5.7.2.4 and
//! 5.7.4.4), so one walk serves both; each reads its own pages through
//! [`WalkedAnswer`].

use crate::{
    FederationService,
    alike_reads::AskedRead,
    answer_pages::AnswerPages,
    answer_position::{AnswerPosition, NextPage},
    answer_standing::AnswerStanding,
    error::FederationError,
    forwarding_url::with_offset,
    incomplete_answer::{IncompleteReason, incomplete_answer},
    not_found_answer::{MissingResource, NotFoundAnswer},
    outcome::ForwardGetOutcome,
    read_fan_out::{ForwardedGetConditions, ForwardedRead, SourceAnswer},
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_continuation::SourceContinuation,
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{query::body::Query, registration::ContextSourceRegistration};
use futures::{StreamExt, future::try_join_all};
use std::{mem, num::NonZeroU32};
use url::Url;

/// One source's answer as a walk gathers it, page by page.
///
/// Each kind of forwarded query reads a fetched page into its own answer; the
/// walk only needs to take a page's elements and warnings over and to tell two
/// elements for the same entity apart.
pub(crate) trait WalkedAnswer: Sized {
    /// One element of the Entity Array the source answers with.
    type Element;

    /// Read one fetched page, beside how many elements it carried. A 404 that says
    /// nothing of what was asked for is found is read as an answer without an element,
    /// and any other as `None`. A later page answered 404 is not read.
    fn read(registration: &ContextSourceRegistration, outcome: ForwardGetOutcome) -> ReadPage<Self>;

    /// The elements gathered into this answer.
    fn elements(&mut self) -> &mut Vec<Self::Element>;

    /// The clause 6.3.17 warnings gathered into this answer.
    fn warnings(&mut self) -> &mut Vec<NgsiLdWarning>;

    /// The identifier of the entity an element stands for, when it names one.
    fn identifier(element: &Self::Element) -> Option<Identifier>;

    /// Take over what a later page of the same answer reported beside its
    /// elements, once the walk has taken the elements themselves.
    fn absorb(&mut self, page: Self);
}

/// One page of a source's answer, read.
pub(crate) struct ReadPage<A> {
    /// What the page was read into; `None` for a 404 that contributes nothing.
    pub(crate) answer: Option<A>,
    /// How many elements the page carried, as the source counts them: the
    /// members of an Entity Array, one for a single entity, none for anything
    /// else (including any the broker then discards, such as an expired
    /// entity (clause 5.7.2.4)), because that is what the source's own `offset`
    /// counts.
    pub(crate) sent: usize,
}

impl<A> ReadPage<A> {
    /// A page that carried no element.
    pub(crate) const fn empty(answer: Option<A>) -> ReadPage<A> {
        ReadPage { answer, sent: 0 }
    }
}

/// The page size each source is asked for.
///
/// Only a hint: clause 5.5.9.1 lets a source answer with fewer entities than
/// asked, which is why a short page never ends the walk. One thousand is the
/// largest page the core API guarantees a source accepts.
pub(crate) const SOURCE_PAGE_SIZE: NonZeroU32 = NonZeroU32::MIN.saturating_add(999);

/// What one fetched page leaves the walk with.
enum PageEnd {
    /// The walk goes on with this request.
    Continue(NextPage),
    /// The walk is over; the warning says why, when the answer is incomplete.
    Stop(Option<NgsiLdWarning>),
}

/// One exchange of a walk.
enum Fetch {
    /// A GET of a query page.
    Get(Result<Url, FederationError>),
    /// A POST batch query page.
    Post(Result<Url, FederationError>, Box<Query>),
}

impl FederationService {
    /// Walk every target's answer to its end, concurrently up to the
    /// forwarding concurrency, and read what each gathered (clause 5.7.2.4).
    ///
    /// The first walk to cross `budget` ends them all: the walks still in
    /// flight are dropped and no target still waiting is contacted.
    ///
    /// Targets whose requests don't differ walk one answer side by side, each
    /// page of it asked for once.
    ///
    /// # Errors
    ///
    /// Returns [`ResultBudgetExceeded`] once the targets together have
    /// answered more distinct entities, or sent more elements, than `budget`
    /// allows.
    pub(crate) async fn fan_out_walk<A: WalkedAnswer + Send>(
        &self,
        targets: Vec<(ContextSourceRegistration, ForwardedRead)>,
        conditions: ForwardedGetConditions<'_>,
        budget: &ResultBudget,
    ) -> Result<Vec<SourceAnswer<A>>, ResultBudgetExceeded> {
        let alike = self.alike_reads(targets, conditions).await;
        let mut walks = fan_out_unordered(alike, self.csr_concurrency.get(), |reads| {
            try_join_all(reads.into_iter().map(|asked| async move {
                let AskedRead { registration, read, answers } = asked;
                self.walk_source::<A>(&registration, read, conditions.reading(answers.as_ref()), budget).await
            }))
        });
        let mut gathered = Vec::new();
        while let Some(walked) = walks.next().await {
            gathered.extend(walked?);
        }
        Ok(gathered)
    }

    /// Walk one source's answer from `first` to its last page, charging each
    /// page to `budget`: every element the source sent as a row, and the
    /// entities the walk kept as entities unless the source is auxiliary.
    ///
    /// # Errors
    ///
    /// Returns [`ResultBudgetExceeded`] once everything charged to `budget`,
    /// by this walk and every other one sharing it, exceeds it. The walk asks
    /// before each request, so it sends none once another walk has crossed the
    /// limit.
    pub(crate) async fn walk_source<A: WalkedAnswer>(
        &self,
        registration: &ContextSourceRegistration,
        first: ForwardedRead,
        conditions: ForwardedGetConditions<'_>,
        budget: &ResultBudget,
    ) -> Result<SourceAnswer<A>, ResultBudgetExceeded> {
        budget.check()?;
        let mode = registration.access.mode.unwrap_or_default();
        let (outcome, mut next) = self.first_page(registration, first, conditions).await;
        let mut standing = AnswerStanding::after(&outcome, conditions.acted_on);
        let mut position = AnswerPosition::default();
        let ReadPage { answer, sent: first_sent } = A::read(registration, outcome);
        position.advance(first_sent);
        let Some(mut gathered) = answer else {
            return Ok(SourceAnswer {
                registration: registration.id.clone(), // clone: the answer names the registration it came from after the walk returns
                mode,
                standing,
                entry: None,
            });
        };
        let first_page = mem::take(gathered.elements());
        *gathered.elements() = position.fresh::<A>(first_page, conditions.pages);
        budget.charge_page(first_sent, gathered.elements().iter().map(A::identifier))?;
        // The offset walk of the POST binding ends on the first empty page.
        let is_spent = first_sent == 0 && matches!(next, PageEnd::Continue(NextPage::Offset { .. }));
        if is_spent || position.holds_all(conditions.named) {
            next = PageEnd::Stop(None);
        }
        loop {
            let request = match next {
                PageEnd::Stop(warning) => {
                    gathered.warnings().extend(warning);
                    break;
                }
                PageEnd::Continue(request) => request,
            };
            budget.check()?;
            if !position.first_request_of(&request) {
                gathered.warnings().push(incomplete_answer(&registration.id, IncompleteReason::PointedBack));
                break;
            }
            let (outcome, following) = match request {
                NextPage::Pointer(url) => {
                    let outcome = self.fetch_page(registration, Fetch::Get(Ok(url)), conditions).await;
                    let following = pointer_continuation(registration, &outcome, conditions.pages);
                    (outcome, following)
                }
                NextPage::Offset { url, body } => {
                    let page = with_offset(&url, position.elements);
                    let outcome = self.fetch_page(registration, Fetch::Post(Ok(page), body.clone()), conditions).await; // clone: every page repeats the body
                    (outcome, PageEnd::Continue(NextPage::Offset { url, body }))
                }
            };
            let ReadPage { answer: page, sent } = match outcome {
                success @ ForwardGetOutcome::Success(_) => A::read(registration, success),
                ForwardGetOutcome::NotFound(NotFoundAnswer { warnings, missing }) => {
                    gathered.warnings().extend(warnings);
                    gathered.warnings().extend(unread_page(registration, &following, missing));
                    break;
                }
                failure @ (ForwardGetOutcome::ErrorStatus(_) | ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected) => {
                    // Clause 6.3.17: the entities already gathered stand, and
                    // the failure says the answer is incomplete. A refusal of a
                    // later page is a refusal of the read all the same.
                    let refused = AnswerStanding::after(&failure, conditions.acted_on);
                    if refused.is_refusal() {
                        standing = refused;
                    }
                    gathered.warnings().extend(failure.warning(&registration.id));
                    break;
                }
            };
            position.advance(sent);
            let Some(mut page) = page else {
                break;
            };
            let fresh = position.fresh::<A>(mem::take(page.elements()), conditions.pages);
            budget.charge_page(sent, fresh.iter().map(A::identifier))?;
            let progressed = !fresh.is_empty();
            gathered.elements().extend(fresh);
            gathered.absorb(page);
            next = match following {
                PageEnd::Continue(_) | PageEnd::Stop(_) if position.holds_all(conditions.named) => PageEnd::Stop(None),
                // The offset walk ends on the first empty page, and on the first
                // page adding nothing new: a source that ignores `offset`
                // answers its whole result again rather than an empty page.
                PageEnd::Continue(NextPage::Offset { .. }) if sent == 0 || !progressed => PageEnd::Stop(None),
                // The pointer says whether a page follows, but a source that
                // answers nothing for as many entities as the query may gather
                // promises what it never gives.
                PageEnd::Continue(NextPage::Pointer(_)) if budget.limits().are_spent_by(position.empty_pages, SOURCE_PAGE_SIZE.get()) => {
                    PageEnd::Stop(Some(incomplete_answer(&registration.id, IncompleteReason::EmptyPagesWithNext)))
                }
                continuing @ (PageEnd::Continue(_) | PageEnd::Stop(_)) => continuing,
            };
        }
        Ok(SourceAnswer {
            registration: registration.id.clone(), // clone: the answer names the registration it came from after the walk returns
            mode,
            standing,
            entry: Some(gathered),
        })
    }

    /// Fetch the page `first` asks for, and say where it leaves the walk.
    async fn first_page(
        &self,
        registration: &ContextSourceRegistration,
        first: ForwardedRead,
        conditions: ForwardedGetConditions<'_>,
    ) -> (ForwardGetOutcome, PageEnd) {
        match first {
            ForwardedRead::Get(url) => {
                let outcome = self.fetch_page(registration, Fetch::Get(url), conditions).await;
                let next = pointer_continuation(registration, &outcome, conditions.pages);
                (outcome, next)
            }
            ForwardedRead::PostQuery { url, body } => {
                let first_url = url.as_ref().ok().cloned(); // clone: the later pages repeat the first page's URL
                let outcome = self.fetch_page(registration, Fetch::Post(url, body.clone()), conditions).await; // clone: every page repeats the body
                let next = first_url.map_or(PageEnd::Stop(None), |url| PageEnd::Continue(NextPage::Offset { url, body }));
                (outcome, next)
            }
        }
    }

    /// Fetch one page, telling the source the location of the map in use
    /// (clause 5.5.14).
    async fn fetch_page(&self, registration: &ContextSourceRegistration, fetch: Fetch, conditions: ForwardedGetConditions<'_>) -> ForwardGetOutcome {
        let read = conditions.read_of(registration);
        match fetch {
            Fetch::Get(url) => self.forward_get(read, url, conditions.cacheability).await,
            Fetch::Post(url, body) => self.forward_post_query(read, url, &body).await,
        }
    }
}

/// The warning of a later page the source answered with a 404 of `missing`, the walk
/// going on as `following` says; none past the end of an offset walk, whose page this
/// broker counted on to and the source never named.
fn unread_page(registration: &ContextSourceRegistration, following: &PageEnd, missing: MissingResource) -> Option<NgsiLdWarning> {
    let is_past_the_end = matches!(
        (following, missing),
        (PageEnd::Continue(NextPage::Offset { .. }), MissingResource::RequestedData)
    );
    (!is_past_the_end).then(|| incomplete_answer(&registration.id, IncompleteReason::NextPageGone))
}

/// Where a GET page's `next` pointer leaves the walk of an answer in `pages`.
fn pointer_continuation(registration: &ContextSourceRegistration, outcome: &ForwardGetOutcome, pages: AnswerPages) -> PageEnd {
    match outcome {
        ForwardGetOutcome::Success(response) if pages.go_on_by_window(response.partial_page.as_ref()) => PageEnd::Stop(None),
        ForwardGetOutcome::Success(response) => match &response.continuation {
            SourceContinuation::Complete => PageEnd::Stop(None),
            // clone: the walk owns the URL of the page it fetches next
            SourceContinuation::Next(url) => PageEnd::Continue(NextPage::Pointer(Url::clone(url))),
            SourceContinuation::Unfollowable { reason, .. } => PageEnd::Stop(Some(incomplete_answer(&registration.id, IncompleteReason::Unfollowable(reason)))),
        },
        ForwardGetOutcome::NotFound(_) | ForwardGetOutcome::ErrorStatus(_) | ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected => {
            PageEnd::Stop(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        FederationService,
        fixed_registration_store::{FixedRegistrationStore, NoLocalEntities},
        forwarded_query::client_query::ClientQuery,
        forwarding_url::offset_of,
        incomplete_answer::{IncompleteReason, incomplete_answer},
        instance_budget::{InstanceBudget, InstanceBudgetExceeded},
        linked_pages::LinkedPages,
        local_source::LocalSource,
        mock_source::{answer_in_turn, endpoint, received},
        operation::ForwardingOperation,
        outcome::{ForwardReadOutcome, ForwardedEntities, ForwardedTemporalEntities},
        partial_page::PartialPage,
        query_forwarding_error::QueryForwardingError,
        refused_aggregate::RefusedAggregate,
        request::{CsrModeFilter, EntityMapInUse, ForwardQueryRequest, ForwardTemporalQueryRequest, QueryDelivery, TriggeringRequest},
        result_budget::{ResultBudget, ResultBudgetExceeded, ResultLimits},
        source_paging::{HistoryBudget, SourcePage, SourcePaging, TemporalAnswer},
        source_reach::SourceReach,
        split_entities::SplitEntities,
    };
    use andromeda_configuration::schema::federation::FederationConfig;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_http_headers::{
        ngsild_warning::{NgsiLdWarning, WarnCode},
        warn_text::WARN_TEXT_BYTES,
    };
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, context_source_alias::ContextSourceAlias, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::{
        registration::ContextSourceRegistration,
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
    use andromeda_ngsi_ld_request::query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters};
    use andromeda_registration::store::registration_directory::RegistrationDirectory;
    use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
    use chrono::Datelike;
    use http::StatusCode;
    use sonic_rs::json;
    use std::{
        iter,
        num::{NonZeroU32, NonZeroUsize},
        ops::Range,
        sync::Arc,
    };
    use wiremock::{MockServer, ResponseTemplate};

    /// The query resource every GET page of these walks lands on.
    const QUERY_PATH: &str = "/ngsi-ld/v1/entities";
    /// The temporal query resource every GET page of a temporal walk lands on.
    const TEMPORAL_PATH: &str = "/ngsi-ld/v1/temporal/entities";
    /// The batch query resource every POST page lands on.
    const BATCH_PATH: &str = "/ngsi-ld/v1/entityOperations/query";

    /// A mock Context Source listening on an ephemeral local port.
    async fn source() -> MockServer {
        MockServer::start().await
    }

    /// An inclusive registration of `Vehicle` pointing at `source`, advertising
    /// `operations`.
    fn registration(source: &MockServer, operations: &[&str]) -> ContextSourceRegistration {
        registration_of(source, "urn:ngsi-ld:ContextSourceRegistration:walk", "inclusive", operations)
    }

    /// The registration `id` of `Vehicle` under `mode` pointing at `source`,
    /// advertising `operations`.
    fn registration_of(source: &MockServer, id: &str, mode: &str, operations: &[&str]) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": id,
            "type": "ContextSourceRegistration",
            "endpoint": endpoint(source),
            "mode": mode,
            "operations": operations,
            "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration")
    }

    fn service(registration: ContextSourceRegistration) -> FederationService {
        service_over(Arc::new(FixedRegistrationStore::new(vec![registration])))
    }

    /// A walking service choosing among what `store` holds.
    fn service_over(store: Arc<FixedRegistrationStore>) -> FederationService {
        service_configured(store, &FederationConfig::default())
    }

    /// A walking service choosing among what `store` holds, under `config`.
    fn service_configured(store: Arc<FixedRegistrationStore>, config: &FederationConfig) -> FederationService {
        let census = store.census();
        FederationService::new(
            Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
            store,
            census,
            Arc::new(NoLocalEntities),
            JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
            LocalSource::new(
                ContextSourceAliases::new(ContextSourceAlias::new("walking-broker").expect("a valid alias")),
                TenantRef::UnnamedDefault,
            ),
            config,
        )
        .expect("the service builds")
    }

    /// One page of `count` Vehicles numbered from `first`, pointing at `next`
    /// when given.
    fn page(first: usize, count: usize, next: Option<&str>) -> ResponseTemplate {
        let entities: Vec<sonic_rs::Value> = (first..first + count)
            .map(|number| json!({"id": format!("urn:ngsi-ld:Vehicle:{number:04}"), "type": "Vehicle"}))
            .collect();
        let page = ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(&entities).expect("the page serializes"), "application/json");
        match next {
            Some(next) => page.insert_header("link", format!("<{next}>; rel=\"next\"")),
            None => page,
        }
    }

    /// One page holding the Vehicles `numbers` names, in that order.
    fn listed_page(numbers: &[usize]) -> ResponseTemplate {
        let entities: Vec<sonic_rs::Value> = numbers
            .iter()
            .map(|number| json!({"id": format!("urn:ngsi-ld:Vehicle:{number:04}"), "type": "Vehicle"}))
            .collect();
        ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(&entities).expect("the page serializes"), "application/json")
    }

    fn failure(status: StatusCode) -> ResponseTemplate {
        ResponseTemplate::new(status)
    }

    /// Limits of `entities` distinct entities and `rows` source rows.
    fn limits(entities: u32, rows: u32) -> ResultLimits {
        ResultLimits {
            distinct_entities: NonZeroU32::new(entities).expect("a positive entity limit"),
            source_rows: NonZeroU32::new(rows).expect("a positive row limit"),
        }
    }

    /// Forward `type=Vehicle` through `delivery` under an entity limit of
    /// `maximum` and no row ceiling it could reach.
    async fn walk(service: &FederationService, delivery: QueryDelivery, maximum: u32) -> Result<ForwardReadOutcome<ForwardedEntities>, QueryForwardingError> {
        walk_under(service, delivery, limits(maximum, u32::MAX)).await
    }

    /// Forward `type=Vehicle` through `delivery` under `limits`.
    async fn walk_under(
        service: &FederationService,
        delivery: QueryDelivery,
        limits: ResultLimits,
    ) -> Result<ForwardReadOutcome<ForwardedEntities>, QueryForwardingError> {
        walk_against(service, delivery, &ResultBudget::new(limits)).await
    }

    /// Forward `type=Vehicle` through `delivery`, charging `budget`.
    async fn walk_against(
        service: &FederationService,
        delivery: QueryDelivery,
        budget: &ResultBudget,
    ) -> Result<ForwardReadOutcome<ForwardedEntities>, QueryForwardingError> {
        let query: EntityQueryParameters = serde_urlencoded::from_str("type=Vehicle").expect("a valid query");
        let context = ContextSpec::none();
        let request = ForwardQueryRequest {
            client_query: ClientQuery::EntityQuery(&query),
            delivery,
            split: SplitEntities::Complete,
            context: &context,
            triggering: TriggeringRequest::default(),
            csf: None,
            geo: None,
            entity_map: EntityMapInUse::None,
            budget,
        };
        let matched = service.match_query(&ContextTarget::Live, &request).await?;
        service.forward_query(&ContextTarget::Live, request, matched.into_registrations()).await
    }

    /// One temporal page of `count` Vehicles numbered from `first`, answered
    /// with `status`, pointing at `next` and carrying `content_range` when given.
    fn temporal_page(first: usize, count: usize, status: StatusCode, next: Option<&str>, content_range: Option<&str>) -> ResponseTemplate {
        let entities: Vec<sonic_rs::Value> = (first..first + count)
            .map(|number| {
                json!({
                    "id": format!("urn:ngsi-ld:Vehicle:{number:04}"),
                    "type": "Vehicle",
                    "speed": [{"type": "Property", "value": number, "observedAt": "2020-01-01T00:00:00Z"}]
                })
            })
            .collect();
        let page = ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(&entities).expect("the page serializes"), "application/json");
        let page = match next {
            Some(next) => page.insert_header("link", format!("<{next}>; rel=\"next\"")),
            None => page,
        };
        match content_range {
            Some(content_range) => page.insert_header("content-range", content_range),
            None => page,
        }
    }

    /// Forward a temporal `type=Vehicle` query walking every source page under
    /// an entity limit of `maximum` and no row ceiling it could reach.
    async fn temporal_walk(service: &FederationService, maximum: u32) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        temporal_walk_under(service, limits(maximum, u32::MAX)).await
    }

    /// Forward a temporal `type=Vehicle` query walking every source page under
    /// `limits`.
    async fn temporal_walk_under(
        service: &FederationService,
        limits: ResultLimits,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let query: TemporalQueryParameters =
            serde_urlencoded::from_str("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z").expect("a valid temporal query");
        let budget = ResultBudget::new(limits);
        let context = ContextSpec::none();
        service
            .forward_temporal_query(
                &ContextTarget::Live,
                ForwardTemporalQueryRequest {
                    client_query: &query,
                    split: SplitEntities::Complete,
                    context: &context,
                    operation: ForwardingOperation::QueryTemporalEntity,
                    triggering: TriggeringRequest::default(),
                    csf: None,
                    geo: None,
                    mode_filter: CsrModeFilter::All,
                    reach: SourceReach::Every,
                    entity_map: EntityMapInUse::None,
                    paging: SourcePaging::Walk(&budget),
                    refused: RefusedAggregate::Reported,
                },
            )
            .await
    }

    /// The identifiers a temporal walk gathered, in the order the source sent them.
    fn temporal_gathered(outcome: &ForwardReadOutcome<ForwardedTemporalEntities>) -> Vec<String> {
        outcome
            .results
            .iter()
            .flat_map(|answer| answer.entities.iter().filter_map(|entity| entity.id().map(ToString::to_string)))
            .collect()
    }

    /// The identifiers the walk gathered, in the order the source sent them.
    fn gathered(outcome: &ForwardReadOutcome<ForwardedEntities>) -> Vec<String> {
        outcome
            .results
            .iter()
            .flat_map(|answer| answer.entities.iter().map(|received| received.state.id().as_str().to_owned()))
            .collect()
    }

    fn warnings(outcome: &ForwardReadOutcome<ForwardedEntities>) -> Vec<&NgsiLdWarning> {
        outcome.results.iter().flat_map(|answer| answer.warnings.iter()).collect()
    }

    /// Whether `outcome` carries a warning with `code` whose text holds `text`.
    fn warned(outcome: &ForwardReadOutcome<ForwardedEntities>, code: WarnCode, text: &str) -> bool {
        warnings(outcome)
            .iter()
            .any(|warning| warning.code() == code && warning.text().as_str().contains(text))
    }

    fn positive(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("a positive limit")
    }

    /// The bound a forwarded query was refused for.
    fn refusal<T>(outcome: Result<ForwardReadOutcome<T>, QueryForwardingError>) -> ResultBudgetExceeded {
        match outcome {
            Err(QueryForwardingError::TooManyResults(exceeded)) => exceeded,
            Err(QueryForwardingError::Federation(error)) => panic!("the walk must be refused for its budget, not fail: {error}"),
            Err(QueryForwardingError::TooManyInstances(exceeded)) => panic!("the walk must be refused for its entities: {exceeded}"),
            Ok(outcome) => panic!("the walk must be refused, it gathered {} answers", outcome.results.len()),
        }
    }

    fn numbered(range: Range<usize>) -> Vec<String> {
        range.map(|number| format!("urn:ngsi-ld:Vehicle:{number:04}")).collect()
    }

    /// Clauses 5.5.9.1 and 6.3.10: the walk follows every `next` pointer, and a
    /// page shorter than the limit asked for does not end it. Only a page
    /// without a pointer does.
    #[tokio::test]
    async fn the_walk_follows_every_next_pointer_past_short_pages_to_the_last_page() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [
                page(0, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")),
                page(2, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=4")),
                page(4, 1, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..5));
        assert!(warnings(&outcome).is_empty(), "{:?}", warnings(&outcome));
        let requests = received(&source).await;
        let queries: Vec<Option<&str>> = requests.iter().map(|request| request.url.query()).collect();
        pretty_assertions::assert_eq!(queries.len(), 3);
        assert!(queries[0].is_some_and(|query| query.contains("limit=1000")), "{queries:?}");
        pretty_assertions::assert_eq!(queries[1], Some("type=Vehicle&offset=2"));
        pretty_assertions::assert_eq!(queries[2], Some("type=Vehicle&offset=4"));
    }

    /// Clause 5.5.9.1: an answer without a `next` pointer is complete after its
    /// first page.
    #[tokio::test]
    async fn an_answer_without_a_next_pointer_is_read_once() {
        let source = source().await;
        answer_in_turn(&source, "GET", QUERY_PATH, [page(0, 3, None)]).await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..3));
        pretty_assertions::assert_eq!(received(&source).await.len(), 1);
    }

    /// A source pointing back at a page it already answered cannot keep the
    /// walk going: what was gathered stands, and a warning says the answer is
    /// incomplete (clause 6.3.17).
    #[tokio::test]
    async fn a_repeated_next_pointer_ends_the_walk_with_a_warning() {
        let source = source().await;
        let looping = "/ngsi-ld/v1/entities?type=Vehicle&offset=2";
        answer_in_turn(&source, "GET", QUERY_PATH, [page(0, 2, Some(looping)), page(2, 2, Some(looping))]).await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..4));
        pretty_assertions::assert_eq!(received(&source).await.len(), 2);
        assert!(warned(&outcome, WarnCode::RevalidationFailed, "already answered"), "{:?}", warnings(&outcome));
    }

    /// Clause 5.5.9.1: the pointer says that a page follows, whatever the one it
    /// comes with holds. However long the run of empty pages, the walk reads on.
    #[tokio::test]
    async fn an_empty_page_that_points_onward_is_followed() {
        let source = source().await;
        let next = |offset: usize| format!("/ngsi-ld/v1/entities?type=Vehicle&offset={offset}");
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [
                page(0, 2, Some(&next(2))),
                page(2, 0, Some(&next(3))),
                page(2, 0, Some(&next(4))),
                page(2, 0, Some(&next(5))),
                page(2, 1, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 10_000).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..3));
        pretty_assertions::assert_eq!(warnings(&outcome), Vec::<&NgsiLdWarning>::new());
    }

    /// A source whose empty pages point onward for ever is asked for as many as
    /// hold the entities the query may gather, and reported.
    #[tokio::test]
    async fn empty_pages_that_point_onward_for_ever_end_the_walk_with_a_warning() {
        let source = source().await;
        let next = |offset: usize| format!("/ngsi-ld/v1/entities?type=Vehicle&offset={offset}");
        let first = page(0, 2, Some(&next(2)));
        let empty = (3..10).map(|offset| page(2, 0, Some(&next(offset))));
        answer_in_turn(&source, "GET", QUERY_PATH, iter::once(first).chain(empty)).await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 4_000).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
        pretty_assertions::assert_eq!(received(&source).await.len(), 5);
        assert!(warned(&outcome, WarnCode::RevalidationFailed, "empty pages"), "{:?}", warnings(&outcome));
    }

    /// Clause 6.3.17: a page that fails keeps what the earlier pages gathered
    /// and reports the failure as a warning, never as the query's failure.
    #[tokio::test]
    async fn a_failing_page_keeps_what_was_gathered_and_warns() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [
                page(0, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")),
                failure(StatusCode::INTERNAL_SERVER_ERROR),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
        assert!(
            warned(&outcome, WarnCode::MiscellaneousPersistentWarning, "HTTP 500"),
            "{:?}",
            warnings(&outcome)
        );
    }

    /// Table 6.3.17-1: a later page answered 404 is an error response from a
    /// source that pointed at it, so the walk ends with a 299 and keeps what
    /// the earlier pages gathered. Only a 404 for the whole answer is the
    /// normal empty answer of clause 6.3.17.
    #[tokio::test]
    async fn a_next_page_the_source_no_longer_finds_ends_the_walk_with_a_persistent_warning() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [page(0, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")), failure(StatusCode::NOT_FOUND)],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
        let [warning] = warnings(&outcome).try_into().expect("one warning");
        pretty_assertions::assert_eq!(warning.code(), WarnCode::MiscellaneousPersistentWarning);
        assert!(warning.text().as_str().contains("no longer found the next page"), "{warning}");
    }

    /// Clause 6.3.17: a source asked for the page past its last entity by an `offset`
    /// this broker counted may answer that nothing is found, which ends its answer in
    /// full. A 404 of anything else says that the page could not be read.
    #[tokio::test]
    async fn a_404_past_the_end_of_an_offset_walk_ends_the_answer_in_full() {
        let problem =
            |name: &str| failure(StatusCode::NOT_FOUND).set_body_json(json!({"type": format!("https://uri.etsi.org/ngsi-ld/errors/{name}"), "title": "none"}));
        for (past_the_end, warned) in [
            (failure(StatusCode::NOT_FOUND), 0),
            (problem("ResourceNotFound"), 0),
            (problem("NonexistentTenant"), 1),
        ] {
            let source = source().await;
            answer_in_turn(&source, "POST", BATCH_PATH, [page(0, 2, None), past_the_end]).await;
            let service = service(registration(&source, &["queryBatch"]));

            let outcome = walk(&service, QueryDelivery::Batch, 100).await.expect("the walk completes");

            pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
            pretty_assertions::assert_eq!(received(&source).await.len(), 2);
            pretty_assertions::assert_eq!(warnings(&outcome).len(), warned);
        }
    }

    /// A query for Linked Entities names each, so the page that completes them is the last
    /// one asked for, by either binding. An answer that lacks one is walked to its end.
    #[tokio::test]
    async fn an_answer_holding_every_linked_entity_is_not_asked_for_another_page() {
        for (operation, delivery, path) in [("queryBatch", "POST", BATCH_PATH), ("queryEntity", "GET", QUERY_PATH)] {
            for (held, requests) in [(2, 1), (1, 2)] {
                let source = source().await;
                let pages = [page(0, held, Some("/ngsi-ld/v1/entities?offset=2")), page(2, 0, None)];
                answer_in_turn(&source, delivery, path, pages).await;
                let service = service(registration(&source, &[operation]));
                let named = "id=urn:ngsi-ld:Vehicle:0000,urn:ngsi-ld:Vehicle:0001&type=Vehicle";
                let query: EntityQueryParameters = serde_urlencoded::from_str(named).expect("a valid query");
                let context = ContextSpec::none();
                let budget = ResultBudget::new(limits(100, u32::MAX));
                let request = ForwardQueryRequest {
                    client_query: ClientQuery::LinkedEntityQuery(&query),
                    delivery: QueryDelivery::Query,
                    split: SplitEntities::Complete,
                    context: &context,
                    triggering: TriggeringRequest::default(),
                    csf: None,
                    geo: None,
                    entity_map: EntityMapInUse::None,
                    budget: &budget,
                };
                let matched = service.match_query(&ContextTarget::Live, &request).await.expect("the registration matches");
                let outcome = service.forward_query(&ContextTarget::Live, request, matched.into_registrations()).await;
                let outcome = outcome.expect("the walk completes");

                pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..held), "{operation}");
                pretty_assertions::assert_eq!(received(&source).await.len(), requests, "{operation}");
                pretty_assertions::assert_eq!(warnings(&outcome).len(), 0, "{operation}");
            }
        }
    }

    /// A request this broker cannot build never reaches the source: its
    /// warning says so without blaming the source, and nothing is recorded on
    /// the registration, whose Table 5.2.9-2 counters count requests sent.
    #[tokio::test]
    async fn a_request_that_cannot_be_prepared_is_reported_without_blaming_the_source_and_not_recorded() {
        let source = source().await;
        answer_in_turn(&source, "GET", QUERY_PATH, [page(0, 2, None)]).await;
        let mut unresolvable = registration(&source, &["queryEntity"]);
        unresolvable.access.context_source_info = sonic_rs::from_value(&json!([
            {"key": "jsonldContext", "value": "http://contexts.invalid/never-fetched.jsonld"}
        ]))
        .expect("valid context source info");
        let store = Arc::new(FixedRegistrationStore::new(vec![unresolvable]));
        let service = service_over(Arc::clone(&store));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), Vec::<String>::new());
        pretty_assertions::assert_eq!(received(&source).await.len(), 0);
        pretty_assertions::assert_eq!(store.recorded_outcomes(), 0);
        let [warning] = warnings(&outcome).try_into().expect("one warning");
        pretty_assertions::assert_eq!(warning.code(), WarnCode::MiscellaneousWarning);
        assert!(warning.text().as_str().contains("could not be prepared and was not sent"), "{warning}");
        assert!(!warning.text().as_str().contains("did not respond"), "{warning}");
        assert!(!warning.text().as_str().contains("contexts.invalid"), "{warning}");
    }

    /// Clause 6.3.17 relays what a source reports about the sources behind it;
    /// a relayed text past the bound arrives cut, so one source cannot grow the
    /// response header without limit.
    #[tokio::test]
    async fn a_relayed_warning_is_cut_to_the_text_bound() {
        let source = source().await;
        let relayed = format!("299 - \"{}\"", "x".repeat(147_000));
        answer_in_turn(&source, "GET", QUERY_PATH, [page(0, 1, None).insert_header("ngsild-warning", relayed.as_str())]).await;
        let store = Arc::new(FixedRegistrationStore::new(vec![registration(&source, &["queryEntity"])]));
        let service = service_over(Arc::clone(&store));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..1));
        pretty_assertions::assert_eq!(store.recorded_outcomes(), 1);
        let [warning] = warnings(&outcome).try_into().expect("one warning");
        pretty_assertions::assert_eq!(warning.code(), WarnCode::MiscellaneousPersistentWarning);
        pretty_assertions::assert_eq!(warning.text().quoted().to_string().len(), WARN_TEXT_BYTES);
        assert!(warning.text().as_str().ends_with("..."), "{warning}");
    }

    /// Clause 4.12: once the sources together gather more than the request's
    /// budget, the query is refused with `TooManyResults`.
    #[tokio::test]
    async fn a_walk_exceeding_the_budget_is_refused_with_too_many_results() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [page(0, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")), page(2, 2, None)],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let refused = refusal(walk(&service, QueryDelivery::Query, 3).await);

        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::DistinctEntities { maximum: positive(3) });
    }

    /// Clause 4.12: the first walk to cross the limit ends the query. Ten
    /// sources each answer four entities of their own over two pages under an
    /// entity limit of 3 and a concurrency of 2, so only the sources the walk
    /// had started are ever contacted.
    #[tokio::test]
    async fn a_walk_crossing_the_limit_leaves_the_waiting_sources_uncontacted() {
        let mut sources = Vec::new();
        let mut registrations = Vec::new();
        for index in 0..10_usize {
            let source = source().await;
            let next = format!("/ngsi-ld/v1/entities?type=Vehicle&offset=2&walk={index}");
            answer_in_turn(
                &source,
                "GET",
                QUERY_PATH,
                [page(index * 10, 2, Some(next.as_str())), page(index * 10 + 2, 2, None)],
            )
            .await;
            registrations.push(registration_of(
                &source,
                &format!("urn:ngsi-ld:ContextSourceRegistration:crossing-{index}"),
                "inclusive",
                &["queryEntity"],
            ));
            sources.push(source);
        }
        let mut config = FederationConfig::default();
        config.forwarding.max_concurrent = NonZeroUsize::MIN.saturating_add(1);
        let service = service_configured(Arc::new(FixedRegistrationStore::new(registrations)), &config);

        let refused = refusal(walk(&service, QueryDelivery::Query, 3).await);

        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::DistinctEntities { maximum: positive(3) });
        let mut contacted = 0;
        for source in &sources {
            if !received(source).await.is_empty() {
                contacted += 1;
            }
        }
        assert!(contacted <= 2, "{contacted} of the ten sources were contacted");
    }

    /// A budget another walk has already crossed sends no request at all, so a
    /// source never starts an answer the query is already refused for.
    #[tokio::test]
    async fn a_budget_already_crossed_sends_no_request() {
        let source = source().await;
        answer_in_turn(&source, "GET", QUERY_PATH, [page(0, 2, None)]).await;
        let service = service(registration(&source, &["queryEntity"]));
        let budget = ResultBudget::new(limits(1, u32::MAX));
        let crossing = (0..2_u32).map(|number| Some(format!("urn:ngsi-ld:Vehicle:{number:04}").parse().expect("a valid identifier")));
        assert!(budget.charge_page(2, crossing).is_err());

        let refused = refusal(walk_against(&service, QueryDelivery::Query, &budget).await);

        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::DistinctEntities { maximum: positive(1) });
        pretty_assertions::assert_eq!(received(&source).await.len(), 0);
    }

    /// A budget the answer fits into exactly is not exceeded.
    #[tokio::test]
    async fn a_walk_gathering_exactly_the_budget_completes() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [page(0, 2, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")), page(2, 2, None)],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 4).await.expect("the walk fits its budget");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..4));
    }

    /// Clause 4.3.6.1: the broker contacts the registration it matched, so a
    /// pointer to another origin is not followed.
    #[tokio::test]
    async fn a_next_pointer_to_another_origin_is_not_followed() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [page(0, 2, Some("http://elsewhere.invalid/ngsi-ld/v1/entities?offset=2"))],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
        pretty_assertions::assert_eq!(received(&source).await.len(), 1);
        assert!(warned(&outcome, WarnCode::RevalidationFailed, "origin"), "{:?}", warnings(&outcome));
        assert!(
            !warnings(&outcome).iter().any(|warning| warning.text().as_str().contains("elsewhere.invalid")),
            "{:?}",
            warnings(&outcome)
        );
    }

    /// A source that ignores `offset` answers its whole result again; the
    /// offset walk ends on the first page that adds nothing new, gathering each
    /// entity once rather than until the budget refuses the query.
    #[tokio::test]
    async fn an_offset_walk_over_a_source_ignoring_offset_ends_on_the_first_repeat() {
        let source = source().await;
        answer_in_turn(&source, "POST", BATCH_PATH, [page(0, 2, None)]).await;
        let service = service(registration(&source, &["queryBatch"]));

        let outcome = walk(&service, QueryDelivery::Batch, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..2));
        pretty_assertions::assert_eq!(received(&source).await.len(), 2);
    }

    /// An entity a source answers on two pages is one entity of its answer.
    #[tokio::test]
    async fn an_entity_answered_on_two_pages_is_gathered_once() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            QUERY_PATH,
            [page(0, 3, Some("/ngsi-ld/v1/entities?type=Vehicle&offset=2")), page(2, 3, None)],
        )
        .await;
        let service = service(registration(&source, &["queryEntity"]));

        let outcome = walk(&service, QueryDelivery::Query, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..5));
    }

    /// An entity answered with its `id` and `type` alone is read as what the
    /// source was asked for: among its aggregates it is one without any, and
    /// among the instances that follow them up a history without an instance.
    #[tokio::test]
    async fn a_bare_entity_is_read_as_what_its_source_was_asked_for() {
        let client: TemporalQueryParameters =
            serde_urlencoded::from_str("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=avg")
                .expect("a valid temporal query");
        let latest = client.latest_in_window();
        let entities = ResultBudget::new(limits(100, u32::MAX));
        let instances = InstanceBudget::new(positive(100));
        let history = HistoryBudget {
            entities: &entities,
            instances: &instances,
        };
        for (query, paging, aggregated) in [
            (&client, SourcePaging::Walk(&entities), true),
            (
                &client,
                SourcePaging::WalkHistory {
                    budget: history,
                    scope: ScopeStanding::Kept,
                },
                false,
            ),
            (&latest, SourcePaging::Walk(&entities), false),
        ] {
            let source = source().await;
            answer_in_turn(&source, "GET", TEMPORAL_PATH, [page(0, 1, None)]).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let context = ContextSpec::none();
            let request = ForwardTemporalQueryRequest {
                client_query: query,
                split: SplitEntities::Complete,
                context: &context,
                operation: ForwardingOperation::QueryTemporalEntity,
                triggering: TriggeringRequest::default(),
                csf: None,
                geo: None,
                mode_filter: CsrModeFilter::All,
                reach: SourceReach::Every,
                entity_map: EntityMapInUse::None,
                paging,
                refused: RefusedAggregate::Reported,
            };
            let outcome = service.forward_temporal_query(&ContextTarget::Live, request).await.expect("the walk completes");
            pretty_assertions::assert_eq!(temporal_gathered(&outcome), numbered(0..1), "{paging:?}");
            let read = matches!(outcome.results[0].entities[0], TemporalHistory::Aggregates(_));
            pretty_assertions::assert_eq!(read, aggregated, "{paging:?}");
        }
    }

    /// Clause 5.7.4.4: "The result of each remote query is an Entity Array"
    /// merged into the result, so a temporal query follows every `next`
    /// pointer of the source's answer, as an entity query does.
    #[tokio::test]
    async fn a_temporal_query_follows_every_next_pointer_of_the_source() {
        let source = source().await;
        let next = "/ngsi-ld/v1/temporal/entities?type=Vehicle&offset=2";
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(0, 2, StatusCode::OK, Some(next), None),
                temporal_page(2, 1, StatusCode::OK, None, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = temporal_walk(&service, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(temporal_gathered(&outcome), numbered(0..3));
        pretty_assertions::assert_eq!(received(&source).await.len(), 2);
        assert!(outcome.results.iter().all(|answer| answer.partial_pages.is_empty()));
    }

    /// Clause 6.3.10: every page the source cut short with a 206 says where,
    /// and the answer keeps each of those `Content-Range`s for the merge.
    #[tokio::test]
    async fn every_partial_page_of_a_temporal_answer_keeps_its_content_range() {
        let source = source().await;
        let next = "/ngsi-ld/v1/temporal/entities?type=Vehicle&offset=1";
        let first_range = "DateTime 2019-01-01T00:00:00Z-2020-01-01T00:00:00Z/*";
        let second_range = "DateTime 2019-01-01T00:00:00Z-2020-02-01T00:00:00Z/*";
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(0, 1, StatusCode::PARTIAL_CONTENT, Some(next), Some(first_range)),
                temporal_page(1, 1, StatusCode::PARTIAL_CONTENT, None, Some(second_range)),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = temporal_walk(&service, 100).await.expect("the walk completes");

        let ranges: Vec<String> = outcome
            .results
            .iter()
            .flat_map(|answer| answer.partial_pages.iter().filter_map(PartialPage::range).map(ToString::to_string))
            .collect();
        pretty_assertions::assert_eq!(ranges, vec![first_range.to_owned(), second_range.to_owned()]);
        pretty_assertions::assert_eq!(temporal_gathered(&outcome), numbered(0..2));
    }

    /// A 206 that does not say where it stopped cannot be combined with the
    /// rest of the history, so the client is warned its part may be
    /// incomplete, and the answer keeps the page as cut short at no range.
    #[tokio::test]
    async fn a_partial_temporal_page_without_a_content_range_is_reported() {
        let source = source().await;
        answer_in_turn(&source, "GET", TEMPORAL_PATH, [temporal_page(0, 1, StatusCode::PARTIAL_CONTENT, None, None)]).await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = temporal_walk(&service, 100).await.expect("the walk completes");

        assert_unreadable_range_reported(&outcome);
        pretty_assertions::assert_eq!(temporal_gathered(&outcome), numbered(0..1));
    }

    /// A 206 whose `Content-Range` cannot be read says no more than one
    /// without it.
    #[tokio::test]
    async fn a_partial_temporal_page_with_an_unreadable_content_range_is_reported() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [temporal_page(0, 1, StatusCode::PARTIAL_CONTENT, None, Some("DateTime yesterday-today/*"))],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = temporal_walk(&service, 100).await.expect("the walk completes");

        assert_unreadable_range_reported(&outcome);
    }

    /// The answer carries the 111 warning of a 206 without a readable range,
    /// and keeps that page alone as cut short at no range.
    fn assert_unreadable_range_reported(outcome: &ForwardReadOutcome<ForwardedTemporalEntities>) {
        let warnings: Vec<&NgsiLdWarning> = outcome.results.iter().flat_map(|answer| answer.warnings.iter()).collect();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code() == WarnCode::RevalidationFailed && warning.text().as_str().contains("without a readable Content-Range")),
            "{warnings:?}"
        );
        let pages: Vec<&PartialPage> = outcome.results.iter().flat_map(|answer| answer.partial_pages.iter()).collect();
        pretty_assertions::assert_eq!(pages, vec![&PartialPage::Unranged]);
    }

    /// Clause 4.12: a temporal walk gathering more entities than the budget is
    /// refused with `TooManyResults`, exactly as an entity query is.
    #[tokio::test]
    async fn a_temporal_walk_exceeding_the_budget_is_refused_with_too_many_results() {
        let source = source().await;
        let next = "/ngsi-ld/v1/temporal/entities?type=Vehicle&offset=2";
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(0, 2, StatusCode::OK, Some(next), None),
                temporal_page(2, 2, StatusCode::OK, None, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let refused = refusal(temporal_walk(&service, 3).await);

        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::DistinctEntities { maximum: positive(3) });
    }

    /// Three sources answering the same Vehicles `0000` to `0004`, each under
    /// an inclusive registration advertising `operation`, answering `answer`
    /// on `path`.
    async fn three_overlapping_sources(path: &str, operation: &str, answer: impl Fn() -> ResponseTemplate) -> (Vec<MockServer>, FederationService) {
        let mut sources = Vec::new();
        let mut registrations = Vec::new();
        for index in 0..3 {
            let source = source().await;
            answer_in_turn(&source, "GET", path, [answer()]).await;
            registrations.push(registration_of(
                &source,
                &format!("urn:ngsi-ld:ContextSourceRegistration:overlap-{index}"),
                "inclusive",
                &[operation],
            ));
            sources.push(source);
        }
        (sources, service_over(Arc::new(FixedRegistrationStore::new(registrations))))
    }

    /// Clause 5.7.2.4 merges the sources' answers into one entity each, so
    /// three sources holding the same five entities answer five entities: the
    /// entity limit counts them once, and only the row ceiling sees all
    /// fifteen elements.
    #[tokio::test]
    async fn three_sources_holding_the_same_entities_are_gathered_under_the_entity_limit() {
        let (_sources, service) = three_overlapping_sources(QUERY_PATH, "queryEntity", || page(0, 5, None)).await;

        let outcome = walk_under(&service, QueryDelivery::Query, limits(5, 15))
            .await
            .expect("the walk fits its limits");

        pretty_assertions::assert_eq!(outcome.results.len(), 3);
        for answer in &outcome.results {
            let ids: Vec<String> = answer.entities.iter().map(|received| received.state.id().as_str().to_owned()).collect();
            pretty_assertions::assert_eq!(ids, numbered(0..5));
        }
    }

    /// Clause 4.12: the elements every source sends, duplicates included, are
    /// bounded too, and the refusal names that bound.
    #[tokio::test]
    async fn sources_fetching_past_the_row_ceiling_are_refused_naming_source_rows() {
        let (_sources, service) = three_overlapping_sources(QUERY_PATH, "queryEntity", || page(0, 5, None)).await;

        let refused = refusal(walk_under(&service, QueryDelivery::Query, limits(5, 14)).await);

        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::SourceRows { maximum: positive(14) });
    }

    /// Walk two inclusive sources answering entities 0 to 4 and an auxiliary
    /// one answering 0, 1, 2, 100 and 101 under `distinct_entities`, returning
    /// the walk and the auxiliary source.
    async fn walk_beside_an_auxiliary_source(distinct_entities: u32) -> (Result<ForwardReadOutcome<ForwardedEntities>, QueryForwardingError>, MockServer) {
        let mut registrations = Vec::new();
        let mut sources = Vec::new();
        for index in 0..2 {
            let inclusive = source().await;
            answer_in_turn(&inclusive, "GET", QUERY_PATH, [page(0, 5, None)]).await;
            registrations.push(registration_of(
                &inclusive,
                &format!("urn:ngsi-ld:ContextSourceRegistration:inclusive-{index}"),
                "inclusive",
                &["queryEntity"],
            ));
            sources.push(inclusive);
        }
        let auxiliary = source().await;
        answer_in_turn(&auxiliary, "GET", QUERY_PATH, [listed_page(&[0, 1, 2, 100, 101])]).await;
        registrations.push(registration_of(
            &auxiliary,
            "urn:ngsi-ld:ContextSourceRegistration:auxiliary",
            "auxiliary",
            &["queryEntity"],
        ));
        let service = service_over(Arc::new(FixedRegistrationStore::new(registrations)));
        (walk_under(&service, QueryDelivery::Query, limits(distinct_entities, 15)).await, auxiliary)
    }

    /// Clause 5.7.2.4: an entity only an auxiliary source answers is part of
    /// the result, so it is charged as an entity, while one it shares with
    /// another source counts once: seven distinct entities, fifteen rows.
    #[tokio::test]
    async fn an_auxiliary_source_charges_the_entities_only_it_answers() {
        let (outcome, auxiliary) = walk_beside_an_auxiliary_source(7).await;
        let outcome = outcome.expect("the walk fits its limits");
        pretty_assertions::assert_eq!(gathered(&outcome).len(), 15);
        pretty_assertions::assert_eq!(received(&auxiliary).await.len(), 1);

        let (refused, _auxiliary) = walk_beside_an_auxiliary_source(6).await;
        assert!(refused.is_err(), "the two entities only the auxiliary source answers cross a limit of six");
    }

    /// The temporal walk shares the request's budget the same way: three
    /// sources answering the same three entities charge each once.
    #[tokio::test]
    async fn a_temporal_walk_over_overlapping_sources_charges_each_entity_once() {
        let (_sources, service) = three_overlapping_sources(TEMPORAL_PATH, "queryTemporal", || temporal_page(0, 3, StatusCode::OK, None, None)).await;

        let outcome = temporal_walk_under(&service, limits(3, 9)).await.expect("the walk fits its limits");

        pretty_assertions::assert_eq!(temporal_gathered(&outcome).len(), 9);
    }

    /// A source that judges each page as it reads it refuses the read when it
    /// refuses a later page: what it answered so far stands, and the read is
    /// followed up as one refused at once.
    #[tokio::test]
    async fn a_source_refusing_a_later_page_is_refusing_and_one_failing_it_is_not() {
        for (status, refusing) in [(StatusCode::BAD_REQUEST, 1), (StatusCode::SERVICE_UNAVAILABLE, 0)] {
            let source = source().await;
            let next = "/ngsi-ld/v1/temporal/entities?type=Vehicle&offset=2";
            answer_in_turn(
                &source,
                "GET",
                TEMPORAL_PATH,
                [temporal_page(0, 2, StatusCode::OK, Some(next), None), ResponseTemplate::new(status)],
            )
            .await;
            let service = service(registration(&source, &["queryTemporal"]));

            let outcome = temporal_walk_under(&service, limits(10, 10)).await.expect("the walk fits its limits");

            pretty_assertions::assert_eq!(temporal_gathered(&outcome), numbered(0..2), "{status}");
            pretty_assertions::assert_eq!(outcome.sources.refusing.len(), refusing, "{status}");
        }
    }

    /// Forward a temporal `type=Vehicle` query asking every source for its
    /// page of three entities starting at `offset`, or for those `linked` holds
    /// of it, charged to `budget`.
    async fn temporal_page_at(
        service: &FederationService,
        offset: u32,
        linked: &LinkedPages,
        budget: &ResultBudget,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let query: TemporalQueryParameters =
            serde_urlencoded::from_str("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z").expect("a valid temporal query");
        let context = ContextSpec::none();
        service
            .forward_temporal_query(
                &ContextTarget::Live,
                ForwardTemporalQueryRequest {
                    client_query: &query,
                    split: SplitEntities::Complete,
                    context: &context,
                    operation: ForwardingOperation::QueryTemporalEntity,
                    triggering: TriggeringRequest::default(),
                    csf: None,
                    geo: None,
                    mode_filter: CsrModeFilter::All,
                    reach: SourceReach::Every,
                    entity_map: EntityMapInUse::None,
                    paging: SourcePaging::Page {
                        page: SourcePage { limit: 3, offset },
                        linked,
                        budget,
                    },
                    refused: RefusedAggregate::Reported,
                },
            )
            .await
    }

    /// Clause 4.12: every explicit page of one request is charged to that
    /// request's budget, so the page that takes its distinct entities past the
    /// limit is refused, however few the page itself carries.
    #[tokio::test]
    async fn explicit_pages_of_one_request_share_its_entity_limit() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [temporal_page(0, 3, StatusCode::OK, None, None), temporal_page(3, 3, StatusCode::OK, None, None)],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));
        let budget = ResultBudget::new(limits(5, u32::MAX));

        let unlinked = LinkedPages::default();
        let first = temporal_page_at(&service, 0, &unlinked, &budget)
            .await
            .expect("three entities fit a limit of five");
        let refused = refusal(temporal_page_at(&service, 3, &unlinked, &budget).await);

        pretty_assertions::assert_eq!(temporal_gathered(&first), numbered(0..3));
        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::DistinctEntities { maximum: positive(5) });
        let requests = received(&source).await;
        let offsets: Vec<bool> = requests
            .iter()
            .map(|request| request.url.query().is_some_and(|query| query.contains("offset=3")))
            .collect();
        pretty_assertions::assert_eq!(offsets, vec![false, true]);
    }

    /// The elements every source sends on an explicit page, duplicates
    /// included, are charged against the row ceiling: three sources answering
    /// the same three entities send nine rows.
    #[tokio::test]
    async fn an_explicit_page_whose_sources_send_past_the_row_ceiling_is_refused_naming_source_rows() {
        let (_sources, service) = three_overlapping_sources(TEMPORAL_PATH, "queryTemporal", || temporal_page(0, 3, StatusCode::OK, None, None)).await;

        let unlinked = LinkedPages::default();
        let fits = temporal_page_at(&service, 0, &unlinked, &ResultBudget::new(limits(3, 9)))
            .await
            .expect("nine rows fit a ceiling of nine");
        let refused = refusal(temporal_page_at(&service, 0, &unlinked, &ResultBudget::new(limits(3, 8))).await);

        pretty_assertions::assert_eq!(temporal_gathered(&fits).len(), 9);
        pretty_assertions::assert_eq!(refused, ResultBudgetExceeded::SourceRows { maximum: positive(8) });
    }

    /// Clause 6.3.10: a page is asked for as the source named it, whatever the
    /// offset, and the outcome says what page each source names next. Past one that
    /// says nothing of its place a pointer to another origin can't be read on, which is
    /// reported. So is a 404 for a page the source named, and one past the end is not.
    #[tokio::test]
    async fn an_explicit_page_a_source_named_is_asked_for_as_it_named_it() {
        let source = source().await;
        let elsewhere = "http://elsewhere:1026/ngsi-ld/v1/temporal/entities?cursor=b";
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(0, 1, StatusCode::OK, Some("/ngsi-ld/v1/temporal/entities?cursor=a"), None),
                temporal_page(0, 1, StatusCode::OK, Some(elsewhere), None),
                temporal_page(1, 1, StatusCode::OK, Some("/ngsi-ld/v1/temporal/entities?cursor=c"), None),
                failure(StatusCode::NOT_FOUND),
                failure(StatusCode::NOT_FOUND),
            ],
        )
        .await;
        let registration = registration(&source, &["queryTemporal"]);
        let registration_id = registration.id.clone();
        let service = service(registration);
        let budget = ResultBudget::new(limits(5, u32::MAX));

        let mut linked = LinkedPages::default();
        let mut read = Vec::new();
        for offset in [0, 3, 6, 9, 12] {
            let outcome = temporal_page_at(&service, offset, &linked, &budget).await.expect("the pages fit");
            linked = outcome.sources.linked;
            read.push((
                linked.follow(&registration_id),
                outcome.results.iter().map(|answer| answer.warnings.len()).sum::<usize>(),
            ));
        }

        pretty_assertions::assert_eq!(read, vec![(true, 0), (false, 1), (true, 0), (false, 1), (false, 0)]);
        let requests = received(&source).await;
        let asked: Vec<Option<&str>> = requests.iter().map(|request| request.url.query()).collect();
        pretty_assertions::assert_eq!(asked[1], Some("cursor=a"));
        assert!(asked[2].is_some_and(|query| query.contains("offset=6")), "{asked:?}");
    }

    /// Clause 5.5.9.1: a pointer to another origin says that the answer goes on, and a
    /// page can hold fewer elements than were asked for. The next one is asked for past
    /// as many as were sent, and nothing is reported of an answer read to its end.
    #[tokio::test]
    async fn an_answer_whose_pointers_lead_elsewhere_is_read_on_by_what_was_sent() {
        let source = source().await;
        let elsewhere = Some("http://elsewhere:1026/ngsi-ld/v1/temporal/entities?offset=3");
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(0, 1, StatusCode::OK, elsewhere, None),
                temporal_page(1, 2, StatusCode::OK, elsewhere, None),
                temporal_page(3, 1, StatusCode::OK, None, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));
        let budget = ResultBudget::new(limits(5, u32::MAX));

        let mut linked = LinkedPages::default();
        let mut entities = Vec::new();
        for offset in [0, 3, 6] {
            let outcome = temporal_page_at(&service, offset, &linked, &budget).await.expect("the pages fit");
            pretty_assertions::assert_eq!(outcome.results.iter().map(|answer| answer.warnings.len()).sum::<usize>(), 0);
            entities.extend(temporal_gathered(&outcome));
            linked = outcome.sources.linked;
        }

        pretty_assertions::assert_eq!(entities, numbered(0..4));
        let requests = received(&source).await;
        let offsets: Vec<Option<u64>> = requests.iter().map(|request| offset_of(&request.url)).collect();
        pretty_assertions::assert_eq!(offsets, vec![None, Some(1), Some(3)]);
    }

    /// Clause 6.3.10: a source that cut its answer short holds the rest of the window,
    /// so a 404 to the first page of it is reported, though no pointer named that page.
    #[tokio::test]
    async fn a_404_to_the_rest_of_a_window_a_source_cut_short_is_reported() {
        let source = source().await;
        answer_in_turn(&source, "GET", TEMPORAL_PATH, [failure(StatusCode::NOT_FOUND)]).await;
        let registration = registration(&source, &["queryTemporal"]);
        let registration_id = registration.id.clone();
        let service = service(registration);
        let budget = ResultBudget::new(limits(5, u32::MAX));
        for (promised, expected) in [
            (LinkedPages::default(), vec![]),
            (
                LinkedPages::after_a_cut([registration_id.clone()]),
                vec![incomplete_answer(&registration_id, IncompleteReason::NextPageGone)],
            ),
        ] {
            let outcome = temporal_page_at(&service, 0, &promised, &budget).await.expect("the page fits");
            let warnings: Vec<_> = outcome.results.into_iter().flat_map(|answer| answer.warnings).collect();
            pretty_assertions::assert_eq!(warnings, expected);
        }
    }

    /// Clause 6.23 carries the query in the body, so the POST binding walks by
    /// `offset`, counted in the elements the source sent, and ends on the first
    /// empty page.
    #[tokio::test]
    async fn the_post_binding_walks_by_offset_until_an_empty_page() {
        let source = source().await;
        answer_in_turn(&source, "POST", BATCH_PATH, [page(0, 2, None), page(2, 1, None), page(3, 0, None)]).await;
        let service = service(registration(&source, &["queryBatch"]));

        let outcome = walk(&service, QueryDelivery::Batch, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(gathered(&outcome), numbered(0..3));
        let requests = received(&source).await;
        let queries: Vec<Option<&str>> = requests.iter().map(|request| request.url.query()).collect();
        pretty_assertions::assert_eq!(
            queries,
            vec![
                Some("limit=1000&options=sysAttrs"),
                Some("limit=1000&options=sysAttrs&offset=2"),
                Some("limit=1000&options=sysAttrs&offset=3")
            ]
        );
    }

    /// One temporal page holding `urn:ngsi-ld:Vehicle:0000` with one `speed`
    /// instance per `(value, observedAt)`, each identified by its value,
    /// answered with `status` and carrying `content_range` when given.
    fn history_page(instances: &[(i64, &str)], status: StatusCode, content_range: Option<&str>) -> ResponseTemplate {
        let speed: Vec<sonic_rs::Value> = instances
            .iter()
            .map(|(value, at)| json!({"type": "Property", "value": value, "observedAt": at, "instanceId": format!("urn:ngsi-ld:instance:{value}")}))
            .collect();
        let entities = json!([{"id": "urn:ngsi-ld:Vehicle:0000", "type": "Vehicle", "speed": speed}]);
        let page = ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(&entities).expect("the page serializes"), "application/json");
        match content_range {
            Some(content_range) => page.insert_header("content-range", content_range),
            None => page,
        }
    }

    /// Forward an aggregated temporal `type=Vehicle` query reading the sources'
    /// history to the end, under an instance budget of `instances`.
    async fn history_walk(service: &FederationService, instances: u32) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        budgeted_walk(service, "&format=aggregatedValues&aggrMethods=avg", instances, TemporalAnswer::Instances).await
    }

    /// Forward a temporal `type=Vehicle` query carrying `parameters`, its sources
    /// walked for `asked` under an instance budget of `instances`.
    async fn budgeted_walk(
        service: &FederationService,
        parameters: &str,
        instances: u32,
        asked: TemporalAnswer,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        walk_with_scope(service, parameters, instances, asked, ScopeStanding::Kept).await
    }

    /// [`budgeted_walk`] of a read `scope` says the use for the Scope of.
    async fn walk_with_scope(
        service: &FederationService,
        parameters: &str,
        instances: u32,
        asked: TemporalAnswer,
        scope: ScopeStanding,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        walk_split(service, parameters, instances, asked, (scope, SplitEntities::Split)).await
    }

    /// [`walk_with_scope`] of a query whose entities `split` says the parts of.
    async fn walk_split(
        service: &FederationService,
        parameters: &str,
        instances: u32,
        asked: TemporalAnswer,
        (scope, split): (ScopeStanding, SplitEntities),
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let query: TemporalQueryParameters =
            serde_urlencoded::from_str(&format!("type=Vehicle&timerel=after&timeAt=2019-01-01T00:00:00Z{parameters}")).expect("a valid temporal query");
        let entities = ResultBudget::new(limits(100, u32::MAX));
        let instances = InstanceBudget::new(NonZeroU32::new(instances).expect("a positive budget"));
        let budget = HistoryBudget {
            entities: &entities,
            instances: &instances,
        };
        let paging = match asked {
            TemporalAnswer::AsRequested => SourcePaging::Walk(&entities),
            TemporalAnswer::Instances => SourcePaging::WalkHistory { budget, scope },
            TemporalAnswer::Scope => SourcePaging::WalkScope(budget),
        };
        let context = ContextSpec::none();
        service
            .forward_temporal_query(
                &ContextTarget::Live,
                ForwardTemporalQueryRequest {
                    client_query: &query,
                    split,
                    context: &context,
                    operation: ForwardingOperation::QueryTemporalEntity,
                    triggering: TriggeringRequest::default(),
                    csf: None,
                    geo: None,
                    mode_filter: CsrModeFilter::All,
                    reach: SourceReach::Every,
                    entity_map: EntityMapInUse::None,
                    paging,
                    refused: RefusedAggregate::Reported,
                },
            )
            .await
    }

    /// The values a history walk gathered for the one entity, each instance
    /// identified by its value.
    fn speed_values(outcome: &ForwardReadOutcome<ForwardedTemporalEntities>) -> Vec<i64> {
        outcome
            .results
            .iter()
            .flat_map(|answer| answer.entities.iter())
            .filter_map(TemporalHistory::instances)
            .flat_map(TemporalDocument::instances)
            .filter_map(|(_, instance)| instance.instance_id()?.as_str().rsplit(':').next()?.parse().ok())
            .collect()
    }

    /// Vehicle `number` as a source answers it: in the Scope `/day<day>` from each of
    /// `scopes` on, with one speed on each of `speeds`, days of January 2020.
    fn scoped_vehicle(number: u32, scopes: &[u32], speeds: &[u32]) -> sonic_rs::Value {
        let on = |value: sonic_rs::Value, day: &u32| json!({"type": "Property", "value": value, "observedAt": format!("2020-01-{day:02}T00:00:00Z")});
        let mut entity = json!({"id": format!("urn:ngsi-ld:Vehicle:{number}"), "type": "Vehicle"});
        if !scopes.is_empty() {
            entity["scope"] = json!(scopes.iter().map(|day| on(json!(format!("/day{day}")), day)).collect::<Vec<_>>());
        }
        entity["speed"] = json!(speeds.iter().map(|day| on(json!(day), day)).collect::<Vec<_>>());
        entity
    }

    /// The days the Scope events of vehicle 2 in `outcome` and its speeds are of.
    fn second_vehicle(outcome: &ForwardReadOutcome<ForwardedTemporalEntities>) -> (Vec<u32>, Vec<u32>) {
        let histories = outcome
            .results
            .iter()
            .flat_map(|answer| &answer.entities)
            .filter_map(TemporalHistory::instances);
        let instances = histories
            .filter(|document| document.id().is_some_and(|id| id.as_str() == "urn:ngsi-ld:Vehicle:2"))
            .flat_map(TemporalDocument::instances);
        let (scopes, speeds): (Vec<_>, Vec<_>) = instances.partition(|(name, _)| name.is_scope());
        let days = |held: Vec<(&AttributeName, &InstanceDocument)>| {
            let observed = held.into_iter().filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed));
            observed.map(|observed| observed.day()).collect()
        };
        (days(scopes), days(speeds))
    }

    /// Clause 4.18: a source asked over the rest of the window answers the Scopes in
    /// force there. Of an entity its first answer left out it is asked for the whole
    /// Scope, over the window of the query and without its filters, where the read
    /// keeps one. A source that counts the Scope to `lastN` answers the latest alone.
    #[tokio::test]
    async fn an_entity_first_answered_over_the_rest_of_the_window_has_its_whole_scope() {
        let page = |entities: &[sonic_rs::Value], cut: Option<&str>| {
            let status = if cut.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
            let page = ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(entities).expect("the page serializes"), "application/json");
            cut.map_or_else(|| page.clone(), |cut| page.clone().insert_header("content-range", cut))
        };
        let cut = Some("DateTime 2020-01-01T00:00:00Z-2020-01-09T00:00:00Z/*");
        let first = || scoped_vehicle(1, &[], &[8, 9]);
        for (label, opening, scope, whole, kept) in [
            ("left out", vec![first()], ScopeStanding::Kept, Some(vec![6, 8, 10]), vec![6, 8, 10]),
            ("left out, the latest alone", vec![first()], ScopeStanding::Kept, Some(vec![10]), vec![8, 10]),
            ("left out, of no use", vec![first()], ScopeStanding::LeftOut, None, vec![8, 10]),
            (
                "named",
                vec![first(), scoped_vehicle(2, &[6, 8, 10], &[])],
                ScopeStanding::Kept,
                None,
                vec![6, 8, 10],
            ),
        ] {
            let source = source().await;
            let rest = [scoped_vehicle(1, &[], &[9, 10]), scoped_vehicle(2, &[8, 10], &[20])];
            let mut answers = vec![page(&opening, cut), page(&rest, None)];
            answers.extend(whole.iter().map(|whole| page(&[scoped_vehicle(2, whole, &[20])], None)));
            let asked = answers.len();
            answer_in_turn(&source, "GET", TEMPORAL_PATH, answers).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let outcome = walk_with_scope(&service, "&q=speed%3E1&scopeQ=/day6&attrs=speed", 100, TemporalAnswer::Instances, scope)
                .await
                .expect("the walk is within its budget");
            pretty_assertions::assert_eq!(second_vehicle(&outcome), (kept, vec![20]), "{label}");
            let received = received(&source).await;
            pretty_assertions::assert_eq!(received.len(), asked, "{label}");
            if whole.is_some() {
                let query = received.last().and_then(|request| request.url.query()).expect("a query");
                pretty_assertions::assert_eq!(
                    query,
                    "id=urn%3Angsi-ld%3AVehicle%3A2&type=Vehicle&limit=1000&timerel=after&timeAt=2019-01-01T00%3A00%3A00Z&lastN=1&options=sysAttrs",
                    "{label}"
                );
            }
        }
    }

    /// The answers of a source that holds the vehicles 1 and 2 with a speed on each of
    /// `speeds` and stops at the 9th, to a query with a filter, and to the requests for
    /// the history of what it selects.
    fn filtered_answers(selection: ResponseTemplate) -> [ResponseTemplate; 4] {
        let page = |status, entities: &[sonic_rs::Value]| {
            ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(entities).expect("the page serializes"), "application/json")
        };
        let cut = |entities: &[sonic_rs::Value]| {
            page(StatusCode::PARTIAL_CONTENT, entities).insert_header("content-range", "DateTime 2020-01-01T00:00:00Z-2020-01-09T00:00:00Z/*")
        };
        [
            cut(&[scoped_vehicle(1, &[], &[8])]),
            selection,
            cut(&[scoped_vehicle(1, &[], &[7, 8, 9])]),
            page(StatusCode::OK, &[scoped_vehicle(1, &[], &[9, 10]), scoped_vehicle(2, &[], &[20])]),
        ]
    }

    /// Clause 5.7.4.4 selects an entity by its instances in the interval of the query.
    /// A source that stops short is asked which entities it selects, one it left out
    /// of its answer among them, and for their whole history without the filter.
    #[tokio::test]
    async fn a_filter_selects_over_the_window_of_the_query_alone() {
        let source = source().await;
        let selection = ResponseTemplate::new(200).set_body_raw(
            r#"[{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle"},{"id":"urn:ngsi-ld:Vehicle:2","type":"Vehicle"}]"#,
            "application/json",
        );
        answer_in_turn(&source, "GET", TEMPORAL_PATH, filtered_answers(selection)).await;
        let service = service(registration(&source, &["queryTemporal"]));
        let asked = (ScopeStanding::LeftOut, SplitEntities::Complete);
        let outcome = walk_split(&service, "&q=speed%3E7", 5, TemporalAnswer::Instances, asked)
            .await
            .expect("each of the five instances the history holds is charged once");
        let speeds: Vec<usize> = outcome.results[0].entities.iter().map(TemporalHistory::instance_count).collect();
        pretty_assertions::assert_eq!(speeds, [4, 1]);
        pretty_assertions::assert_eq!(outcome.sources.unfiltered, [0]);
        assert!(outcome.results[0].warnings.is_empty() && outcome.results[0].partial_pages.is_empty());
        let received = received(&source).await;
        let queries: Vec<Option<&str>> = received.iter().map(|request| request.url.query()).collect();
        let (window, rest) = ("timerel=after&timeAt=2019-01-01T00%3A00%3A00Z", "timerel=after&timeAt=2020-01-09T00%3A00%3A00Z");
        let selected = "id=urn%3Angsi-ld%3AVehicle%3A1%2Curn%3Angsi-ld%3AVehicle%3A2";
        pretty_assertions::assert_eq!(
            queries,
            [
                format!("type=Vehicle&limit=1000&q=speed%3E7&{window}&options=sysAttrs"),
                format!("type=Vehicle&limit=1000&q=speed%3E7&{window}&options=sysAttrs&pick=id%2Ctype&lastN=1"),
                format!("type=Vehicle&limit=1000&{window}&options=sysAttrs&{selected}"),
                format!("type=Vehicle&limit=1000&options=sysAttrs&{selected}&{rest}"),
            ]
            .iter()
            .map(|query| Some(query.as_str()))
            .collect::<Vec<_>>()
        );
    }

    /// Clause 4.12: what a request holds is bounded, so an instance asked for again counts
    /// once. The filtered answer of a source counts no more once its history takes its
    /// place, and a history given up for that answer counts no more either.
    #[tokio::test]
    async fn an_instance_asked_for_again_is_charged_once() {
        // Identifiers of `width` digits: more than one URL has room for where they are long.
        let named = |count: u32, width: usize| {
            let entities: Vec<sonic_rs::Value> = (1..=count)
                .map(|number| json!({"id": format!("urn:ngsi-ld:Vehicle:{number:0width$}"), "type": "Vehicle"}))
                .collect();
            ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(&entities).expect("JSON"), "application/json")
        };
        let whole =
            ResponseTemplate::new(StatusCode::OK).set_body_raw(sonic_rs::to_vec(&[scoped_vehicle(1, &[], &[7, 8, 9])]).expect("JSON"), "application/json");
        let [first, _, cut, rest] = filtered_answers(named(2, 1));
        let given_up = [first.clone(), named(90, 100), whole, failure(StatusCode::INTERNAL_SERVER_ERROR)];
        for (answers, maximum, gathered) in [
            ([first.clone(), named(2, 1), cut.clone(), rest.clone()], 5, Some(5)),
            ([first, named(2, 1), cut, rest], 4, None),
            (given_up, 3, Some(1)),
        ] {
            let source = source().await;
            answer_in_turn(&source, "GET", TEMPORAL_PATH, answers).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let asked = (ScopeStanding::LeftOut, SplitEntities::Complete);
            let walked = walk_split(&service, "&q=speed%3E7", maximum, TemporalAnswer::Instances, asked).await;
            let held = walked.map(|outcome| outcome.results[0].entities.iter().map(TemporalHistory::instance_count).sum::<usize>());
            pretty_assertions::assert_eq!(held.ok(), gathered, "with room for {maximum}");
        }
    }

    /// A source that fails to say which entities it selects, or stops short of naming
    /// them all, leaves its first answer, which is complete up to where it stopped
    /// (clause 6.3.10).
    #[tokio::test]
    async fn a_source_that_names_no_selection_leaves_its_first_answer() {
        let some = ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
            .set_body_raw(sonic_rs::to_vec(&[scoped_vehicle(1, &[], &[20])]).expect("JSON"), "application/json")
            .insert_header("Content-Range", "DateTime 2020-01-20T00:00:00Z-2020-01-20T00:00:00Z/1");
        for (selection, warnings) in [(failure(StatusCode::INTERNAL_SERVER_ERROR), 2), (some, 1)] {
            let source = source().await;
            answer_in_turn(&source, "GET", TEMPORAL_PATH, filtered_answers(selection)).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let asked = (ScopeStanding::LeftOut, SplitEntities::Complete);
            let outcome = walk_split(&service, "&scopeQ=/a", 7, TemporalAnswer::Instances, asked)
                .await
                .expect("the walk is within its budget");
            let [answer] = outcome.results.as_slice() else {
                panic!("one source answers");
            };
            pretty_assertions::assert_eq!(answer.entities.iter().map(TemporalHistory::instance_count).collect::<Vec<_>>(), [1]);
            pretty_assertions::assert_eq!((answer.warnings.len(), answer.partial_pages.len()), (warnings, 1));
            pretty_assertions::assert_eq!(outcome.sources.unfiltered, Vec::<usize>::new());
            pretty_assertions::assert_eq!(received(&source).await.len(), 2);
        }
    }

    /// Clause 4.12: the Scope events asked for apart are charged as the instances of
    /// the walk are.
    #[tokio::test]
    async fn the_scope_of_a_late_entity_is_charged_to_the_instance_budget() {
        for (maximum, gathered) in [(8, true), (7, false)] {
            let source = source().await;
            let page = |entity: sonic_rs::Value| ResponseTemplate::new(200).set_body_raw(sonic_rs::to_vec(&[entity]).expect("JSON"), "application/json");
            let cut = ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
                .set_body_raw(sonic_rs::to_vec(&[scoped_vehicle(1, &[], &[8])]).expect("JSON"), "application/json")
                .insert_header("content-range", "DateTime 2020-01-01T00:00:00Z-2020-01-09T00:00:00Z/*");
            let answers = [cut, page(scoped_vehicle(2, &[8, 10], &[20])), page(scoped_vehicle(2, &[6, 8, 10], &[20]))];
            answer_in_turn(&source, "GET", TEMPORAL_PATH, answers).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let outcome = walk_with_scope(&service, "", maximum, TemporalAnswer::Instances, ScopeStanding::Kept).await;
            pretty_assertions::assert_eq!(outcome.is_ok(), gathered, "{maximum}");
        }
    }

    /// Clause 6.3.10: a 206 says up to which instant the source answered, so
    /// the walk asks again from there and folds the rest of the history into
    /// the entity, each instance once; the source is asked for instances, not
    /// for its own aggregate.
    #[tokio::test]
    async fn a_partial_answer_is_resumed_at_its_range_end() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                history_page(
                    &[(1, "2020-01-01T00:00:00Z"), (2, "2020-01-02T00:00:00Z")],
                    StatusCode::PARTIAL_CONTENT,
                    Some("DateTime 2020-01-01T00:00:00Z-2020-01-02T00:00:00Z/4"),
                ),
                history_page(
                    &[(2, "2020-01-02T00:00:00Z"), (3, "2020-01-03T00:00:00Z"), (4, "2020-01-04T00:00:00Z")],
                    StatusCode::OK,
                    None,
                ),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = history_walk(&service, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(speed_values(&outcome), vec![1, 2, 3, 4]);
        assert!(outcome.results.iter().all(|answer| answer.partial_pages.is_empty()));
        let requests = received(&source).await;
        let queries: Vec<&str> = requests.iter().filter_map(|request| request.url.query()).collect();
        pretty_assertions::assert_eq!(queries.len(), 2, "{queries:?}");
        for query in &queries {
            assert!(!query.contains("aggrMethods") && !query.contains("format"), "{query}");
        }
        assert!(queries[1].contains("timerel=after&timeAt=2020-01-02T00%3A00%3A00Z"), "{queries:?}");
    }

    /// A source cut short at the instant it was resumed at makes no progress,
    /// so the walk stops with a warning rather than asking forever.
    #[tokio::test]
    async fn a_range_that_does_not_advance_stops_with_a_warning() {
        let source = source().await;
        let stuck = "DateTime 2020-01-01T00:00:00Z-2020-01-02T00:00:00Z/*";
        for _ in 0..3 {
            answer_in_turn(
                &source,
                "GET",
                TEMPORAL_PATH,
                [history_page(&[(2, "2020-01-02T00:00:00Z")], StatusCode::PARTIAL_CONTENT, Some(stuck))],
            )
            .await;
        }
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = history_walk(&service, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(received(&source).await.len(), 2);
        let warnings: Vec<String> = outcome
            .results
            .iter()
            .flat_map(|answer| answer.warnings.iter().map(ToString::to_string))
            .collect();
        assert!(warnings.iter().any(|warning| warning.contains("cannot be resumed past")), "{warnings:?}");
        assert!(
            outcome.results.iter().all(|answer| answer.partial_pages.len() == 1),
            "the history is complete only up to the stop it could not be resumed past"
        );
    }

    /// A page that named no range cannot be resumed, so the answer still says
    /// it was cut short once the walk resumed the source past its ranged page.
    #[tokio::test]
    async fn a_page_without_a_range_stays_cut_short_once_the_ranged_page_is_resumed() {
        let source = source().await;
        let next = "/ngsi-ld/v1/temporal/entities?type=Vehicle&offset=1";
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [
                temporal_page(1, 1, StatusCode::PARTIAL_CONTENT, Some(next), None),
                history_page(
                    &[(2, "2020-01-02T00:00:00Z")],
                    StatusCode::PARTIAL_CONTENT,
                    Some("DateTime 2019-01-01T00:00:00Z-2020-01-02T00:00:00Z/*"),
                ),
                history_page(&[(2, "2020-01-02T00:00:00Z"), (3, "2020-01-03T00:00:00Z")], StatusCode::OK, None),
            ],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        let outcome = history_walk(&service, 100).await.expect("the walk completes");

        pretty_assertions::assert_eq!(received(&source).await.len(), 3);
        pretty_assertions::assert_eq!(speed_values(&outcome), vec![2, 3]);
        let pages: Vec<&PartialPage> = outcome.results.iter().flat_map(|answer| answer.partial_pages.iter()).collect();
        pretty_assertions::assert_eq!(pages, vec![&PartialPage::Unranged]);
    }

    /// Clause 4.12: once the sources' history holds more instances than the
    /// instance budget, the query is refused with `TooManyResults`.
    #[tokio::test]
    async fn instances_beyond_the_budget_are_too_many_results() {
        let source = source().await;
        answer_in_turn(
            &source,
            "GET",
            TEMPORAL_PATH,
            [history_page(
                &[(1, "2020-01-01T00:00:00Z"), (2, "2020-01-02T00:00:00Z"), (3, "2020-01-03T00:00:00Z")],
                StatusCode::OK,
                None,
            )],
        )
        .await;
        let service = service(registration(&source, &["queryTemporal"]));

        match history_walk(&service, 2).await {
            Err(QueryForwardingError::TooManyInstances(InstanceBudgetExceeded { maximum })) => pretty_assertions::assert_eq!(maximum.get(), 2),
            Err(QueryForwardingError::TooManyResults(exceeded)) => panic!("the entities fit their budget: {exceeded}"),
            Err(QueryForwardingError::Federation(error)) => panic!("the walk must be refused for its instances, not fail: {error}"),
            Ok(outcome) => panic!("the walk must be refused, it gathered {:?}", speed_values(&outcome)),
        }
    }

    /// No `lastN` bounds the Scope history an answer carries, so its events are
    /// charged to the instance budget, and an answer that stops short of the one
    /// instance asked for of each Attribute is not resumed.
    #[tokio::test]
    async fn the_events_of_a_scope_history_are_charged_as_instances_are() {
        let entity = json!([{
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [
                {"type": "Property", "value": "/a", "observedAt": "2020-01-01T00:00:00Z"},
                {"type": "Property", "value": "/b", "observedAt": "2020-01-02T00:00:00Z"}
            ],
            "speed": [{"type": "Property", "value": 1, "observedAt": "2020-01-02T00:00:00Z"}]
        }]);
        for (maximum, gathered) in [(3, true), (2, false)] {
            let source = source().await;
            let answer = ResponseTemplate::new(StatusCode::PARTIAL_CONTENT)
                .set_body_raw(sonic_rs::to_vec(&entity).expect("the page serializes"), "application/json")
                .insert_header("content-range", "DateTime 2020-01-02T00:00:00Z-2020-01-01T00:00:00Z/*");
            answer_in_turn(&source, "GET", TEMPORAL_PATH, [answer]).await;
            let service = service(registration(&source, &["queryTemporal"]));
            let outcome = budgeted_walk(&service, "&lastN=1", maximum, TemporalAnswer::Scope).await;
            pretty_assertions::assert_eq!(outcome.is_ok(), gathered, "{maximum}");
            pretty_assertions::assert_eq!(received(&source).await.len(), 1);
        }
    }
}
