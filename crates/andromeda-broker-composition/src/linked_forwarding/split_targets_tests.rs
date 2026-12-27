//! What the context sources are sent for the parts of split entities, over loopback
//! HTTP.

use crate::linked_forwarding::{LinkedForwarding, split_targets::unread_for};
use andromeda_configuration::{
    human_duration::HumanDuration,
    schema::{
        federation::{
            FederationConfig,
            forwarding::ForwardingConfig,
            query::{FederatedQueryConfig, SplitEntitiesDefault},
        },
        request_limits::RequestLimitsConfig,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    error::EntityError,
    port::{
        linked_target::LinkedTarget,
        split_target::{SplitTarget, TargetAnswers},
        target_reader::TargetReader,
    },
    query::remote_linked::RemoteLinkedEntitySource,
};
use andromeda_federation::{
    FederationService,
    error::FederationError,
    federation_settings::FederationSettings,
    local_entity_type::LocalEntityTypeResolver,
    local_source::LocalSource,
    query_forwarding_error::QueryForwardingError,
    result_budget::ResultBudgetExceeded,
    split_entities::SplitEntities,
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_linked_retrieval::held::HeldIdentifiers;
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_registration::{
    error::RegistrationError,
    registration_census::RegistrationCensus,
    store::{
        forwarding_outcome::ForwardingOutcome,
        preselect::RegistrationPreselect,
        registration_directory::RegistrationDirectory,
        registration_routing::RegistrationRouting,
    },
};
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use async_trait::async_trait;
use axum::{
    Router,
    http::Uri,
    response::{AppendHeaders, IntoResponse},
};
use chrono::{DateTime, Utc};
use futures::future::{BoxFuture, pending, ready};
use http::StatusCode;
use indexmap::IndexSet;
use sonic_rs::{Value, json};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    num::{NonZeroU32, NonZeroUsize},
    slice::from_ref,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Barrier, time::sleep};
use url::form_urlencoded;

/// The type of every entity.
const ROOM: &str = "https://example.com/Room";

/// The type an entity is asked for by where one of a further type is asked for.
const HALL: &str = "https://example.com/Hall";

/// The registrations of a tenant, or none that can be read.
struct Registrations(Option<Vec<ContextSourceRegistration>>);

impl Registrations {
    fn read(&self) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        self.0.clone().ok_or(RegistrationError::StoreUnavailable)
    }
}

#[async_trait]
impl RegistrationDirectory for Registrations {
    async fn get_active(&self, _ids: &[Identifier]) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        self.read()
    }

    async fn get(&self, id: &Identifier) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
        Ok(self.read()?.into_iter().find(|registration| registration.id == *id))
    }

    async fn find_all_active(&self, _after: Option<&Identifier>, _limit: u32) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        self.read()
    }
}

#[async_trait]
impl RegistrationRouting for Registrations {
    async fn find_matching(&self, _preselect: &RegistrationPreselect<'_>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        self.read()
    }

    async fn find_matching_identifiers(
        &self,
        _preselect: &RegistrationPreselect<'_>,
        _modified_since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Identifier>, RegistrationError> {
        Ok(self.read()?.into_iter().map(|registration| registration.id).collect())
    }

    async fn committed_revision(&self) -> Result<CsourceChangeRevision, RegistrationError> {
        Ok(CsourceChangeRevision::from(1))
    }

    async fn record_forwarding_outcome(&self, _id: &Identifier, _outcome: ForwardingOutcome, _at: DateTime<Utc>) -> Result<(), RegistrationError> {
        Ok(())
    }
}

/// A tenant that stores no entity.
struct NoLocalTypes;

impl LocalEntityTypeResolver for NoLocalTypes {
    fn local_entity_types<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _id: &'resolver Identifier,
    ) -> BoxFuture<'resolver, Vec<EntityTypeName>> {
        Box::pin(ready(Vec::new()))
    }

    fn types_of_entities<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _ids: &'resolver [Identifier],
    ) -> BoxFuture<'resolver, HashMap<Identifier, Vec<EntityTypeName>>> {
        Box::pin(ready(HashMap::new()))
    }
}

/// A request a source received.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Received {
    /// Its path.
    path: String,
    /// The identifiers it names as a query.
    ids: Vec<String>,
    /// The types it names.
    types: Vec<String>,
    /// Its `join`, `joinLevel` and `containedBy`, one after another.
    traversal: Vec<String>,
}

/// How many requests a source answers at once.
#[derive(Default)]
struct AtOnce {
    /// Those it is answering.
    now: AtomicUsize,
    /// The most it has.
    most: AtomicUsize,
}

/// How a source answers.
#[derive(Clone)]
enum Answering {
    /// With this status, and what it holds.
    With(StatusCode),
    /// With what it holds, once others were sent a request too.
    Beside(Arc<Barrier>),
    /// With what it holds, but for this Room, for which it fails.
    FailingFor(&'static str),
    /// With what it holds, and that a source of its own did not respond (clause 6.3.17).
    Relaying,
    /// Never.
    Hanging,
    /// With what it holds, but for this Room, for which it never answers.
    HangingFor(&'static str),
}

/// A context source that holds a part of every Room, and what it was sent.
struct Source {
    /// Its registration.
    registration: ContextSourceRegistration,
    /// The requests.
    sent: Arc<Mutex<Vec<Received>>>,
    /// How many of them it answered at once.
    at_once: Arc<AtOnce>,
}

impl Source {
    /// The source of the registration `name`, which advertises `operation`, answering
    /// each request with `status`.
    async fn start(name: &str, operation: &str, status: StatusCode) -> Source {
        Source::answering(name, operation, Answering::With(status), Arc::default()).await
    }

    /// The source of the registration `name`, which advertises `operation`, whose requests
    /// are counted together with those of this one.
    async fn beside(&self, name: &str, operation: &str) -> Source {
        Source::answering(name, operation, Answering::With(StatusCode::OK), Arc::clone(&self.at_once)).await
    }

    /// The source of the registration `name`, which advertises `operation` and answers as
    /// `answering` says.
    async fn answering(name: &str, operation: &str, answering: Answering, at_once: Arc<AtOnce>) -> Source {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&sent);
        let counted = Arc::clone(&at_once);
        let answer = move |uri: Uri| {
            let query = uri.query().unwrap_or_default().to_owned();
            let named = |parameter: &str| -> Vec<String> {
                let named = form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == parameter);
                named.map_or_default(|(_, named)| named.split(',').map(str::to_owned).collect())
            };
            let (ids, types) = (named("id"), named("type"));
            let traversal = ["join", "joinLevel", "containedBy"].map(named).concat();
            let body = match uri.path().strip_prefix("/ngsi-ld/v1/entities/") {
                Some(id) => part(id),
                None => Value::from(ids.iter().map(|id| part(id)).collect::<Vec<_>>()),
            };
            received.lock().expect("the log is not poisoned").push(Received {
                path: uri.path().to_owned(),
                ids,
                types,
                traversal,
            });
            let (counted, answering) = (Arc::clone(&counted), answering.clone());
            async move {
                let (mut status, mut warning) = (StatusCode::OK, None);
                match answering {
                    Answering::With(answered) => status = answered,
                    Answering::Beside(others) => {
                        others.wait().await;
                    }
                    Answering::FailingFor(room) if uri.path().ends_with(room) => status = StatusCode::INTERNAL_SERVER_ERROR,
                    Answering::HangingFor(room) if uri.path().ends_with(room) => pending().await,
                    Answering::FailingFor(_) | Answering::HangingFor(_) => {}
                    Answering::Relaying => warning = Some(("ngsild-warning", "199 source \"no response\"")),
                    Answering::Hanging => pending().await,
                }
                counted.most.fetch_max(counted.now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                sleep(Duration::from_millis(2)).await;
                counted.now.fetch_sub(1, Ordering::SeqCst);
                let headers = [("content-type", "application/json")].into_iter().chain(warning);
                (status, AppendHeaders(headers.collect::<Vec<_>>()), body.to_string()).into_response()
            }
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a loopback port");
        let endpoint = format!("http://{}", listener.local_addr().expect("a bound address"));
        tokio::spawn(axum::serve(listener, Router::new().fallback(answer)).into_future());
        let registration = json!({
            "id": format!("urn:ngsi-ld:ContextSourceRegistration:{name}"),
            "type": "ContextSourceRegistration",
            "endpoint": endpoint,
            "operations": [operation],
            "information": [{"entities": [{"type": ROOM}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        Source {
            registration: sonic_rs::from_value(&registration).expect("a registration"),
            sent,
            at_once,
        }
    }

    /// The source with a registration for the Room `id` alone.
    fn of_the_room(mut self, id: &str) -> Source {
        let one = json!({"entities": [{"type": ROOM, "id": id}]});
        self.registration.coverage.information = vec![sonic_rs::from_value(&one).expect("a registration block")];
        self
    }

    /// The source with a registration for Halls.
    fn of_halls(mut self) -> Source {
        self.registration.coverage.information = vec![sonic_rs::from_value(&json!({"entities": [{"type": HALL}]})).expect("a registration block")];
        self
    }

    /// The source with a registration for the capacity of Halls.
    fn of_hall_capacities(mut self) -> Source {
        let capacity = json!({"entities": [{"type": HALL}], "propertyNames": ["https://example.com/capacity"]});
        self.registration.coverage.information = vec![sonic_rs::from_value(&capacity).expect("a registration block")];
        self
    }

    /// The source with a registration of the endpoint of `other`.
    fn at(mut self, other: &Source) -> Source {
        self.registration.access.endpoint = other.registration.access.endpoint.clone();
        self
    }

    /// The source with a registration that sets the `management` members.
    fn managed(mut self, management: &Value) -> Source {
        self.registration.access.management = Some(sonic_rs::from_value(management).expect("the management members"));
        self
    }

    /// The source with a registration for Rooms and Halls.
    fn of_rooms_and_halls(mut self) -> Source {
        let both = json!({"entities": [{"type": ROOM}, {"type": HALL}]});
        self.registration.coverage.information = vec![sonic_rs::from_value(&both).expect("a registration block")];
        self
    }

    fn sent(&self) -> Vec<Received> {
        self.sent.lock().expect("the log is not poisoned").clone()
    }
}

/// The part a source holds of the Room `id`.
fn part(id: &str) -> Value {
    json!({"id": id, "type": ROOM, "https://example.com/humidity": {"type": "Property", "value": 60}})
}

/// The linked entities of a tenant with `registrations`, one request gathering at most
/// `limit`.
fn forwarding(registrations: Option<Vec<&Source>>, limit: u32) -> LinkedForwarding {
    gathering(registrations, limit, limit)
}

/// The linked entities of a tenant with `registrations`, one request gathering at most
/// `entities` of them in at most `rows` of the sources' answers.
fn gathering(registrations: Option<Vec<&Source>>, entities: u32, rows: u32) -> LinkedForwarding {
    let query = FederatedQueryConfig {
        max_entities: NonZeroU32::new(entities).expect("a positive limit"),
        max_source_rows: NonZeroU32::new(rows).expect("a positive limit"),
        ..FederatedQueryConfig::default()
    };
    configured(
        registrations,
        &FederationConfig {
            query,
            ..FederationConfig::default()
        },
    )
}

/// The linked entities of a tenant with `registrations` under the settings `config`.
fn configured(registrations: Option<Vec<&Source>>, config: &FederationConfig) -> LinkedForwarding {
    let registrations = registrations.map(|sources| sources.iter().map(|source| source.registration.clone()).collect());
    let store = Arc::new(Registrations(registrations));
    let service = FederationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
        store,
        RegistrationCensus::new(1),
        Arc::new(NoLocalTypes),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("andromeda-test").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &FederationSettings::configured(config.clone(), &RequestLimitsConfig::default()).expect("the settings hold"),
    );
    LinkedForwarding::new(Arc::new(service.expect("the service builds")), ContextTarget::Live)
}

/// The identifiers of the first `count` Rooms.
fn rooms(count: usize) -> Vec<String> {
    (1..=count).map(|n| format!("urn:r:{n}")).collect()
}

/// The first `count` Rooms, asked for the first time.
fn targets(count: usize) -> Vec<SplitTarget> {
    rooms(count).iter().map(|id| target(id, ROOM)).collect()
}

/// The Entity `id` of the type `kind`, asked for the first time.
fn target(id: &str, kind: &str) -> SplitTarget {
    SplitTarget {
        id: id.parse().expect("an identifier"),
        types: vec![kind.parse().expect("a type")],
        holders: TargetHolders::Sources,
        asked: Vec::new(),
    }
}

/// The Rooms `answers` holds parts of, once for each part.
fn answered(answers: &TargetAnswers) -> Vec<String> {
    let parts = answers.parts.iter().filter_map(|asked| asked.state.as_ref());
    let mut answered: Vec<String> = parts.map(|part| part.state.id().to_string()).collect();
    answered.sort_unstable();
    answered
}

fn failed(answers: &TargetAnswers) -> Vec<&str> {
    answers.failures.iter().map(|failure| failure.id.as_str()).collect()
}

/// The first `count` Rooms, to be fetched whole.
fn whole_targets(count: usize) -> Vec<LinkedTarget> {
    targets(count).into_iter().map(whole_target).collect()
}

/// `target`, to be fetched whole.
fn whole_target(target: SplitTarget) -> LinkedTarget {
    LinkedTarget {
        id: target.id,
        types: target.types,
        holders: target.holders,
    }
}

/// Table 4.20-1: a source that advertises `retrieveEntity` and no query is asked by that
/// operation, once for each Room it is registered for, for a filter and a join, whole and
/// split Rooms alike. One query names them all to the other.
#[tokio::test]
async fn a_linked_entity_is_retrieved_from_a_source_that_offers_no_query() {
    for reader in [None, Some(TargetReader::Filter), Some(TargetReader::Join)] {
        let queried = Source::start("queried", "queryEntity", StatusCode::OK).await;
        let retrieving = Source::start("retrieving", "retrieveEntity", StatusCode::OK).await;
        let of_one = Source::start("one", "retrieveEntity", StatusCode::OK).await.of_the_room("urn:r:2");
        let forwarding = forwarding(Some(vec![&queried, &retrieving, &of_one]), 10);
        if let Some(reader) = reader {
            let answers = forwarding.fetch_parts(&targets(2).iter().collect::<Vec<_>>(), reader).await;
            let answers = answers.expect("the sources are asked");
            pretty_assertions::assert_eq!(answered(&answers), ["urn:r:1", "urn:r:1", "urn:r:2", "urn:r:2", "urn:r:2"], "{reader:?}");
            pretty_assertions::assert_eq!(failed(&answers), Vec::<&str>::new());
        } else {
            let fetched = forwarding.fetch_targets(&whole_targets(2)).await.expect("the sources are asked");
            let mut merged: Vec<&str> = fetched.entities.iter().map(|received| received.state.id().as_str()).collect();
            merged.sort_unstable();
            pretty_assertions::assert_eq!(merged, rooms(2));
            assert!(fetched.failures.is_empty(), "{:?}", fetched.failures);
        }
        let of_both = Received {
            path: "/ngsi-ld/v1/entities".to_owned(),
            ids: rooms(2),
            types: vec![ROOM.to_owned()],
            traversal: Vec::new(),
        };
        pretty_assertions::assert_eq!(queried.sent(), [of_both]);
        for (source, retrieved) in [(&retrieving, rooms(2)), (&of_one, vec!["urn:r:2".to_owned()])] {
            let mut paths: Vec<String> = source.sent().into_iter().map(|request| request.path).collect();
            paths.sort_unstable();
            let expected: Vec<String> = retrieved.iter().map(|id| format!("/ngsi-ld/v1/entities/{id}")).collect();
            pretty_assertions::assert_eq!(paths, expected, "{reader:?}");
        }
    }
}

/// Clause 4.5.23.1 names no operation a linked Entity is read by. A join of whole Entities
/// retrieves the Room where a source offers that, and queries for it where a source offers a
/// query alone, the levels that are left named to both. A second registration of a source
/// that is sent a retrieval has it sent nothing more, and neither has one for another type.
#[tokio::test]
async fn a_join_of_whole_entities_queries_a_source_that_offers_no_retrieval() {
    let queried = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let retrieving = Source::start("retrieving", "retrieveEntity", StatusCode::OK).await;
    let again = Source::start("again", "queryEntity", StatusCode::OK).await.at(&retrieving);
    let of_halls = Source::start("halls", "queryEntity", StatusCode::OK).await.of_halls();
    let forwarding = forwarding(Some(vec![&queried, &retrieving, &again, &of_halls]), 10);
    let (sensor, room): (Identifier, Identifier) = ("urn:s:1".parse().expect("an identifier"), "urn:r:1".parse().expect("an identifier"));
    let visited: IndexSet<Identifier> = [sensor, room.clone()].into_iter().collect();
    let types = [ROOM.parse().expect("a type")];
    let depth = NonZeroU32::new(3).expect("a positive depth");
    let context = ContextSpec::core_only();

    let fetched = forwarding
        .fetch_linked(&room, &types, depth, HeldIdentifiers::new(&visited, &room), &context)
        .await;

    let fetched = fetched.expect("the sources are asked");
    let rooms: Vec<&str> = fetched.entities.iter().map(|received| received.state.id().as_str()).collect();
    pretty_assertions::assert_eq!(rooms, ["urn:r:1"], "what a query answers is merged with the rest");
    assert!(fetched.failures.is_empty(), "{:?}", fetched.failures);
    let below = |join: &str| [join, "2", "urn:s:1"].map(str::to_owned).to_vec();
    let query = Received {
        path: "/ngsi-ld/v1/entities".to_owned(),
        ids: vec!["urn:r:1".to_owned()],
        types: vec![ROOM.to_owned()],
        traversal: below("inline"),
    };
    let retrieval = Received {
        path: "/ngsi-ld/v1/entities/urn:r:1".to_owned(),
        ids: Vec::new(),
        types: Vec::new(),
        traversal: below("flat"),
    };
    pretty_assertions::assert_eq!((queried.sent(), retrieving.sent()), (vec![query], vec![retrieval]));
    pretty_assertions::assert_eq!((again.sent(), of_halls.sent()), (Vec::new(), Vec::new()));
}

/// Clause 4.3.6.1: a retrieval by a registration for the capacity of Halls asks for no more,
/// so another registration of the source for Rooms has it queried for the Room as well.
#[tokio::test]
async fn a_source_whose_retrieval_brings_a_part_is_queried_for_the_whole() {
    let of_capacity = Source::start("capacity", "retrieveEntity", StatusCode::OK).await.of_hall_capacities();
    let of_rooms = Source::start("rooms", "queryEntity", StatusCode::OK).await.at(&of_capacity);
    let forwarding = forwarding(Some(vec![&of_capacity, &of_rooms]), 10);
    let room: Identifier = "urn:r:1".parse().expect("an identifier");
    let visited: IndexSet<Identifier> = [room.clone()].into_iter().collect();
    let types = [ROOM.parse().expect("a type")];
    let held = HeldIdentifiers::new(&visited, &room);
    let fetched = forwarding.fetch_linked(&room, &types, NonZeroU32::MIN, held, &ContextSpec::core_only()).await;
    pretty_assertions::assert_eq!(fetched.expect("the source is asked").entities.len(), 1);
    let mut paths: Vec<String> = of_capacity.sent().into_iter().map(|request| request.path).collect();
    paths.sort_unstable();
    pretty_assertions::assert_eq!(paths, ["/ngsi-ld/v1/entities", "/ngsi-ld/v1/entities/urn:r:1"]);
}

/// A query source that fails leaves the Room of a join unresolved and is reported.
#[tokio::test]
async fn a_join_of_whole_entities_reports_a_query_that_failed() {
    let failing = Source::start("failing", "queryEntity", StatusCode::INTERNAL_SERVER_ERROR).await;
    let forwarding = forwarding(Some(vec![&failing]), 10);
    let room: Identifier = "urn:r:1".parse().expect("an identifier");
    let visited: IndexSet<Identifier> = [room.clone()].into_iter().collect();
    let types = [ROOM.parse().expect("a type")];
    let held = HeldIdentifiers::new(&visited, &room);
    let fetched = forwarding.fetch_linked(&room, &types, NonZeroU32::MIN, held, &ContextSpec::core_only()).await;
    let fetched = fetched.expect("the source is asked");
    pretty_assertions::assert_eq!(fetched.entities.len(), 0);
    pretty_assertions::assert_eq!(fetched.failures.iter().map(|failure| &failure.id).collect::<Vec<_>>(), [&room]);
}

/// Table 4.20-1: a filter lands on a Room only a source that offers its retrieval holds:
/// the source is registered for its type, and the Room arrives, whole and split.
#[tokio::test]
async fn an_entity_only_a_source_without_a_query_holds_is_found() {
    let retrieving = Source::start("retrieving", "retrieveEntity", StatusCode::OK).await;
    let forwarding = forwarding(Some(vec![&retrieving]), 10);
    let coverage = forwarding.coverage(&[ROOM.parse().expect("a type")]).await.expect("the registrations are read");
    let registered: Vec<Identifier> = coverage.holding.into_iter().map(|source| source.registration).collect();
    pretty_assertions::assert_eq!(registered, from_ref(&retrieving.registration.id));
    let fetched = forwarding.fetch_targets(&whole_targets(2)).await.expect("the source is asked");
    let whole: Vec<String> = fetched.entities.iter().map(|received| received.state.id().to_string()).collect();
    pretty_assertions::assert_eq!(whole, rooms(2));
    let answers = forwarding.fetch_parts(&targets(2).iter().collect::<Vec<_>>(), TargetReader::Filter).await;
    pretty_assertions::assert_eq!(answered(&answers.expect("the source is asked")), rooms(2));
}

/// Clause 6.3.17 has an answer reused within the `cacheDuration` of a registration say so
/// by a warning. The Rooms are answered whole all the same, so none is left unanswered.
#[tokio::test]
async fn a_cached_answer_leaves_no_target_of_a_hop_unanswered() {
    let source = Source::start("cached", "queryEntity", StatusCode::OK).await;
    let source = source.managed(&json!({"cacheDuration": "PT1H"}));
    let forwarding = forwarding(Some(vec![&source]), 10);
    for cached in [false, true] {
        let fetched = forwarding.fetch_targets(&whole_targets(2)).await.expect("the source is asked");
        pretty_assertions::assert_eq!((fetched.entities.len(), source.sent().len()), (2, 1), "cached {cached}");
        pretty_assertions::assert_eq!(!fetched.failures.is_empty(), cached, "{:?}", fetched.failures);
        let unanswered = fetched.failures.iter().any(LinkedResolutionFailure::leaves_unanswered);
        assert!(!unanswered, "cached {cached}: {:?}", fetched.failures);
    }
}

/// `federation.forwarding.max_concurrent` bounds the queries and the retrievals of all
/// pages of a reading together.
#[tokio::test]
async fn at_most_as_many_requests_are_under_way_at_once_as_the_broker_forwards() {
    let config = FederationConfig {
        forwarding: ForwardingConfig {
            max_concurrent: NonZeroUsize::new(4).expect("positive"),
            ..ForwardingConfig::default()
        },
        ..FederationConfig::default()
    };
    let (every, whole) = (targets(450), whole_targets(450));
    let queried = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let retrieving = Source::start("retrieving", "retrieveEntity", StatusCode::OK).await;
    let other = queried.beside("other", "retrieveEntity").await;
    for sources in [vec![&queried], vec![&retrieving], vec![&queried, &other]] {
        let (held, at_once) = (450 * sources.len(), &sources[0].at_once);
        let forwarding = configured(Some(sources.clone()), &config);
        for reader in [TargetReader::Filter, TargetReader::Join] {
            let answers = forwarding.fetch_parts(&every.iter().collect::<Vec<_>>(), reader).await;
            pretty_assertions::assert_eq!(answered(&answers.expect("the sources are asked")).len(), held);
        }
        let fetched = forwarding.fetch_targets(&whole).await.expect("the sources are asked");
        pretty_assertions::assert_eq!(fetched.entities.len(), 450);
        pretty_assertions::assert_eq!(at_once.most.load(Ordering::SeqCst), 4, "{} sources", sources.len());
    }
}

/// A source that takes no query is asked beside the others and not after them.
#[tokio::test]
async fn an_entity_is_retrieved_while_another_source_is_queried() {
    let both = Arc::new(Barrier::new(2));
    let answering = || Answering::Beside(Arc::clone(&both));
    let queried = Source::answering("queried", "queryEntity", answering(), Arc::default()).await;
    let retrieving = Source::answering("retrieving", "retrieveEntity", answering(), Arc::default()).await;
    let forwarding = forwarding(Some(vec![&queried, &retrieving]), 10);
    let (one, whole) = (targets(1), whole_targets(1));
    let answers = forwarding.fetch_parts(&[&one[0]], TargetReader::Filter).await.expect("the sources are asked");
    pretty_assertions::assert_eq!(answered(&answers), ["urn:r:1", "urn:r:1"]);
    let fetched = forwarding.fetch_targets(&whole).await.expect("the sources are asked");
    assert!(fetched.failures.is_empty(), "{:?}", fetched.failures);
}

/// A warning names an Entity that lacks a part, not one the source is not registered
/// for.
#[tokio::test]
async fn a_failing_source_is_reported_for_an_entity_it_is_registered_for() {
    let broken = Source::start("broken", "queryEntity", StatusCode::INTERNAL_SERVER_ERROR).await;
    let broken = broken.of_the_room("urn:r:2");
    let queried = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let forwarding = forwarding(Some(vec![&queried, &broken]), 10);
    let answers = forwarding.fetch_parts(&targets(3).iter().collect::<Vec<_>>(), TargetReader::Join).await;
    pretty_assertions::assert_eq!(failed(&answers.expect("a join is not refused")), ["urn:r:2"]);
    let fetched = forwarding.fetch_targets(&whole_targets(3)).await.expect("the sources are asked");
    let failed: Vec<&str> = fetched.failures.iter().map(|failure| failure.id.as_str()).collect();
    pretty_assertions::assert_eq!(failed, ["urn:r:2"]);
}

/// The two sources answer six rows for the first three Rooms and two for the fourth. A
/// page that comes to more rows than a request takes is reported, and the other stands.
/// Nothing is known of Room 1 as a Hall then, which the request named for Hall 2 alone.
#[tokio::test]
async fn a_page_of_a_join_past_the_rows_of_a_request_leaves_the_other_pages_standing() {
    let first = Source::start("first", "queryEntity", StatusCode::OK).await.of_rooms_and_halls();
    let second = Source::start("second", "queryEntity", StatusCode::OK).await.of_rooms_and_halls();
    let mut asked_for = targets(4);
    asked_for[1].types = vec![HALL.parse().expect("a type")];
    let answers = gathering(Some(vec![&first, &second]), 3, 4)
        .fetch_parts(&asked_for.iter().collect::<Vec<_>>(), TargetReader::Join)
        .await
        .expect("a join is not refused");
    pretty_assertions::assert_eq!((answered(&answers), failed(&answers)), (vec!["urn:r:4".to_owned(); 2], vec!["urn:r:1"]));
    pretty_assertions::assert_eq!(answers.parts.len(), 8);
    for asked in &answers.parts {
        let known = asked_for.iter().find(|target| target.id == asked.id).map(|target| target.types.as_slice());
        pretty_assertions::assert_eq!(Some(asked.types.as_ref()), known, "{}", asked.id);
    }
}

/// `federation.query.max_source_rows` counts what the sources send, whichever way they are
/// asked. Two send six rows for the first three Rooms, more than the four a request takes,
/// so a filter is refused, over whole and split Rooms. A join has a budget for each of its
/// pages. It reports the one that passes it, once, and shows the other.
#[tokio::test]
async fn what_the_sources_send_is_bounded_whichever_way_they_are_asked() {
    for operation in ["queryEntity", "retrieveEntity"] {
        let first = Source::start("first", operation, StatusCode::OK).await;
        let second = Source::start("second", operation, StatusCode::OK).await;
        let forwarding = gathering(Some(vec![&first, &second]), 3, 4);
        let split = forwarding.fetch_parts(&targets(3).iter().collect::<Vec<_>>(), TargetReader::Filter).await;
        assert!(matches!(split, Err(EntityError::LinkedTargets(_))), "split, by {operation}");
        let whole = forwarding.fetch_targets(&whole_targets(3)).await;
        assert!(matches!(whole, Err(EntityError::LinkedTargets(_))), "whole, by {operation}");
        let joined = forwarding.fetch_parts(&targets(4).iter().collect::<Vec<_>>(), TargetReader::Join).await;
        let joined = joined.expect("a join is not refused");
        pretty_assertions::assert_eq!(failed(&joined), ["urn:r:1"], "by {operation}");
        pretty_assertions::assert_eq!(answered(&joined).iter().filter(|id| *id == "urn:r:4").count(), 2, "by {operation}");
        assert!(answered(&joined).len() <= 6, "by {operation}: {:?}", answered(&joined));
    }
}

/// The settings of a broker that waits 200 ms for a source and forwards four requests at
/// once.
fn hurried() -> FederationConfig {
    FederationConfig {
        forwarding: ForwardingConfig {
            max_concurrent: NonZeroUsize::new(4).expect("positive"),
            request_timeout: HumanDuration::from_millis(200),
            ..ForwardingConfig::default()
        },
        ..FederationConfig::default()
    }
}

/// How many Entities of each kind of reading lack an answer, and whom the warnings name.
async fn read_each_way(forwarding: &LinkedForwarding, count: usize) -> [(usize, Vec<String>); 3] {
    let mut readings = Vec::new();
    for reader in [TargetReader::Filter, TargetReader::Join] {
        let answers = forwarding.fetch_parts(&targets(count).iter().collect::<Vec<_>>(), reader).await;
        let answers = answers.expect("the source is asked");
        pretty_assertions::assert_eq!(answers.parts.len(), count, "each is known to be asked for");
        readings.push((count - answered(&answers).len(), failed(&answers).into_iter().map(str::to_owned).collect()));
    }
    let fetched = forwarding.fetch_targets(&whole_targets(count)).await.expect("the source is asked");
    let failures = fetched.failures.iter().map(|failure| failure.id.to_string());
    readings.push((count - fetched.entities.len(), failures.collect()));
    readings.try_into().expect("three readings")
}

/// A source that doesn't respond costs a reading one timeout, as it does by a query, and
/// not one for each four Entities. One warning says so of them all.
#[tokio::test]
async fn a_source_that_does_not_respond_is_asked_for_no_further_entity() {
    let hanging = Source::answering("hanging", "retrieveEntity", Answering::Hanging, Arc::default()).await;
    let began = Instant::now();
    let readings = read_each_way(&configured(Some(vec![&hanging]), &hurried()), 250).await;
    for (unanswered, failures) in readings {
        pretty_assertions::assert_eq!((unanswered, failures.len()), (250, 1), "{failures:?}");
    }
    assert!(
        hanging.sent().len() <= 12,
        "three readings ask four times at most, not {}",
        hanging.sent().len()
    );
    assert!(began.elapsed() < Duration::from_secs(10), "and not a minute: {:?}", began.elapsed());

    let mut refusing = Source::start("refusing", "retrieveEntity", StatusCode::OK).await;
    let unheard = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a loopback port");
    let endpoint = format!("http://{}", unheard.local_addr().expect("a bound address"));
    drop(unheard);
    refusing.registration.access.endpoint = endpoint.parse().expect("an endpoint");
    for (unanswered, failures) in read_each_way(&configured(Some(vec![&refusing]), &hurried()), 50).await {
        pretty_assertions::assert_eq!((unanswered, failures.len()), (50, 1), "{failures:?}");
    }
}

/// An error status is a response, and so is an answer that relays that a source behind it
/// did not respond. The source may answer for the next Entity.
#[tokio::test]
async fn a_source_that_responds_is_asked_for_every_entity() {
    for (answering, unanswered, reported) in [
        (Answering::FailingFor("urn:r:2"), 1, vec!["urn:r:2".to_owned()]),
        (Answering::Relaying, 0, rooms(9)),
    ] {
        let source = Source::answering("responding", "retrieveEntity", answering, Arc::default()).await;
        for (missing, mut failures) in read_each_way(&configured(Some(vec![&source]), &hurried()), 9).await {
            failures.sort_unstable();
            pretty_assertions::assert_eq!((missing, &failures), (unanswered, &reported));
        }
        pretty_assertions::assert_eq!(source.sent().len(), 27);
    }
}

/// What the sources of `forwarding` answer `wanted`, each an Entity and its type, whole or
/// split for a reader: the Entities they hold, and those a warning names.
async fn found(forwarding: &LinkedForwarding, wanted: &[(&str, &str)], reader: Option<TargetReader>) -> (Vec<String>, Vec<String>) {
    let split: Vec<SplitTarget> = wanted.iter().map(|(id, kind)| target(id, kind)).collect();
    if let Some(reader) = reader {
        let answers = forwarding
            .fetch_parts(&split.iter().collect::<Vec<_>>(), reader)
            .await
            .expect("the sources are asked");
        return (answered(&answers), failed(&answers).into_iter().map(str::to_owned).collect());
    }
    let whole: Vec<LinkedTarget> = split.into_iter().map(whole_target).collect();
    let fetched = forwarding.fetch_targets(&whole).await.expect("the sources are asked");
    let mut found: Vec<String> = fetched.entities.iter().map(|received| received.state.id().to_string()).collect();
    found.sort_unstable();
    (found, fetched.failures.iter().map(|failure| failure.id.to_string()).collect())
}

/// Three registrations lead to one endpoint, which never answers for Room 1. The one that
/// waits 50 ms for it is asked for no other Room. The two others are asked: the one for
/// Halls, and the one for Room 2, which the first is registered for too.
#[tokio::test]
async fn an_impatient_registration_silences_no_other_at_its_endpoint() {
    let of_rooms = Source::answering("rooms", "retrieveEntity", Answering::HangingFor("urn:r:1"), Arc::default()).await;
    let of_rooms = of_rooms.managed(&json!({"timeout": 50}));
    let of_halls = Source::start("halls", "retrieveEntity", StatusCode::OK).await.of_halls().at(&of_rooms);
    let of_one = Source::start("one", "retrieveEntity", StatusCode::OK)
        .await
        .of_the_room("urn:r:2")
        .at(&of_rooms);
    let one_at_a_time = FederationConfig {
        forwarding: ForwardingConfig {
            max_concurrent: NonZeroUsize::MIN,
            ..ForwardingConfig::default()
        },
        ..FederationConfig::default()
    };
    let forwarding = configured(Some(vec![&of_rooms, &of_halls, &of_one]), &one_at_a_time);
    for reader in [None, Some(TargetReader::Filter), Some(TargetReader::Join)] {
        let read = found(&forwarding, &[("urn:r:1", ROOM), ("urn:r:2", ROOM), ("urn:h:1", HALL)], reader).await;
        pretty_assertions::assert_eq!(
            read,
            (vec!["urn:h:1".to_owned(), "urn:r:2".to_owned()], vec!["urn:r:1".to_owned()]),
            "{reader:?}"
        );
    }
}

/// An error status holds back the registration that got it for its cooldown, and no other
/// of the endpoint. It is asked for neither Room, and one warning says so of both.
#[tokio::test]
async fn a_registration_held_back_silences_no_other_at_its_endpoint() {
    let of_rooms = Source::answering("rooms", "retrieveEntity", Answering::FailingFor("urn:r:1"), Arc::default()).await;
    let of_rooms = of_rooms.managed(&json!({"cooldown": 60_000}));
    let of_halls = Source::start("halls", "retrieveEntity", StatusCode::OK).await.of_halls().at(&of_rooms);
    for reader in [None, Some(TargetReader::Filter), Some(TargetReader::Join)] {
        let forwarding = forwarding(Some(vec![&of_rooms, &of_halls]), 10);
        let refused = found(&forwarding, &[("urn:r:1", ROOM)], reader).await;
        pretty_assertions::assert_eq!(refused, (Vec::new(), vec!["urn:r:1".to_owned()]), "{reader:?}");
        let (held, unanswered) = found(&forwarding, &[("urn:r:2", ROOM), ("urn:r:3", ROOM), ("urn:h:1", HALL)], reader).await;
        pretty_assertions::assert_eq!((held, unanswered.len()), (vec!["urn:h:1".to_owned()], 1), "{reader:?}: {unanswered:?}");
    }
}

/// An answer reused within its `cacheDuration` (clause 6.3.17) needs no request, so it is
/// read while the registration is held back.
#[tokio::test]
async fn a_cached_answer_is_read_of_a_registration_that_gives_no_response() {
    let source = Source::answering("rooms", "retrieveEntity", Answering::FailingFor("urn:r:1"), Arc::default()).await;
    let source = source.managed(&json!({"cooldown": 60_000, "cacheDuration": "PT1H"}));
    for reader in [None, Some(TargetReader::Filter), Some(TargetReader::Join)] {
        let forwarding = forwarding(Some(vec![&source]), 10);
        for (id, held) in [("urn:r:2", 1), ("urn:r:1", 0)] {
            pretty_assertions::assert_eq!(found(&forwarding, &[(id, ROOM)], reader).await.0.len(), held, "{reader:?}");
        }
        let (held, _) = found(&forwarding, &[("urn:r:1", ROOM), ("urn:r:3", ROOM), ("urn:r:2", ROOM)], reader).await;
        pretty_assertions::assert_eq!(held, ["urn:r:2"], "{reader:?}");
    }
}

/// A request that is not sent says nothing of the Entity: it is asked for in vain by the
/// types it is known by, as by one that got no response, and not found absent by the one
/// type the registration is for.
#[tokio::test]
async fn an_entity_a_silent_registration_is_not_asked_for_is_unanswered() {
    let hanging = Source::answering("hanging", "retrieveEntity", Answering::Hanging, Arc::default()).await;
    let mut wanted = targets(9);
    for target in &mut wanted {
        target.types.push(HALL.parse().expect("a type"));
    }
    let answers = configured(Some(vec![&hanging]), &hurried())
        .fetch_parts(&wanted.iter().collect::<Vec<_>>(), TargetReader::Join)
        .await
        .expect("a join is not refused");
    assert!(hanging.sent().len() <= 4, "{} were sent", hanging.sent().len());
    pretty_assertions::assert_eq!((answers.parts.len(), answers.failures.len()), (9, 1));
    for asked in &answers.parts {
        pretty_assertions::assert_eq!(
            (asked.types.as_ref(), asked.state.is_none()),
            (wanted[0].types.as_slice(), true),
            "{}",
            asked.id
        );
    }
}

/// A filter that needs more than its budget is refused, also where the query for the page
/// failed for another reason, by which it would be decided without what is missing.
#[test]
fn a_passed_budget_goes_before_the_failure_of_a_query() {
    let looped = || {
        QueryForwardingError::from(FederationError::LoopDetected {
            registration: "urn:csr:1".parse().expect("an identifier"),
        })
    };
    let exceeded = || ResultBudgetExceeded::SourceRows { maximum: NonZeroU32::MIN };
    assert!(matches!(
        unread_for(Some(looped()), Some(exceeded())),
        Some(QueryForwardingError::TooManyResults(_))
    ));
    assert!(matches!(unread_for(None, Some(exceeded())), Some(QueryForwardingError::TooManyResults(_))));
    assert!(matches!(unread_for(Some(looped()), None), Some(QueryForwardingError::Federation(_))));
    assert!(unread_for(None, None).is_none());
}

/// Two registrations lead to one source by the same Entities. It can't tell their requests
/// apart, so it is sent one, whichever way it is asked, and answers both.
#[tokio::test]
async fn one_source_under_two_registrations_is_asked_once_whichever_way() {
    for operation in ["queryEntity", "retrieveEntity"] {
        let source = Source::start("first", operation, StatusCode::OK).await;
        let twin = Source::start("second", operation, StatusCode::OK).await.at(&source);
        let forwarding = forwarding(Some(vec![&source, &twin]), 10);
        let answers = forwarding.fetch_parts(&targets(1).iter().collect::<Vec<_>>(), TargetReader::Filter).await;
        pretty_assertions::assert_eq!(answered(&answers.expect("the source is asked")), ["urn:r:1", "urn:r:1"], "by {operation}");
        pretty_assertions::assert_eq!(source.sent().len(), 1, "split, by {operation}");
        let whole = forwarding.fetch_targets(&whole_targets(1)).await.expect("the source is asked");
        pretty_assertions::assert_eq!((whole.entities.len(), whole.failures.len()), (1, 0), "by {operation}");
        pretty_assertions::assert_eq!(source.sent().len(), 2, "whole, by {operation}");
    }
}

/// Clause 4.5.23 degrades a join, so the most Entities one request gathers bounds each
/// of its requests and refuses none. A filter that needs more of them is refused
/// (clause 4.12).
#[tokio::test]
async fn a_join_over_more_entities_than_one_request_gathers_is_asked_for_in_parts() {
    let source = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let forwarding = forwarding(Some(vec![&source]), 2);
    let answers = forwarding
        .fetch_parts(&targets(5).iter().collect::<Vec<_>>(), TargetReader::Join)
        .await
        .expect("a join is not refused");
    pretty_assertions::assert_eq!(answered(&answers), rooms(5));
    pretty_assertions::assert_eq!(failed(&answers), Vec::<&str>::new());
    let mut asked: Vec<usize> = source.sent().iter().map(|request| request.ids.len()).collect();
    asked.sort_unstable();
    pretty_assertions::assert_eq!(asked, [1, 2, 2]);

    let refused = forwarding.fetch_parts(&targets(5).iter().collect::<Vec<_>>(), TargetReader::Filter).await;
    assert!(matches!(refused, Err(EntityError::LinkedTargets(_))));
}

/// A source that fails, whichever way it is asked, leaves the parts of the others, and
/// so does a store that can't be read for its registrations, in a join alone.
#[tokio::test]
async fn a_join_reports_what_could_not_be_read_beside_the_parts_there_are() {
    let queried = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let broken = Source::start("broken", "queryEntity", StatusCode::INTERNAL_SERVER_ERROR).await;
    let unretrieved = Source::start("unretrieved", "retrieveEntity", StatusCode::INTERNAL_SERVER_ERROR).await;
    let answers = forwarding(Some(vec![&queried, &broken, &unretrieved]), 10)
        .fetch_parts(&targets(2).iter().collect::<Vec<_>>(), TargetReader::Join)
        .await
        .expect("a join is not refused");
    pretty_assertions::assert_eq!(answered(&answers), rooms(2));
    pretty_assertions::assert_eq!(failed(&answers), ["urn:r:1", "urn:r:1", "urn:r:2"]);

    let unread = forwarding(None, 10);
    let answers = unread
        .fetch_parts(&targets(2).iter().collect::<Vec<_>>(), TargetReader::Join)
        .await
        .expect("a join is not refused");
    pretty_assertions::assert_eq!((answered(&answers), failed(&answers)), (Vec::new(), vec!["urn:r:1"]));
    assert!(unread.fetch_parts(&targets(2).iter().collect::<Vec<_>>(), TargetReader::Filter).await.is_err());
}

/// One query names Room 1 and Hall 2 and both types, so a source that answers says of
/// each whether it holds a part of it by either type. A retrieval names one entity and
/// its own type. A source that fails says nothing: the entity is not asked of it again
/// by the type it is known by, and by no other type is anything known.
#[tokio::test]
async fn a_source_answers_for_every_entity_and_type_it_is_sent() {
    let (every, own) = ([vec![HALL, ROOM], vec![HALL, ROOM]], [vec![ROOM], vec![HALL]]);
    for (operation, status, answered_by) in [
        ("queryEntity", StatusCode::OK, &every),
        ("queryEntity", StatusCode::NOT_FOUND, &every),
        ("queryEntity", StatusCode::INTERNAL_SERVER_ERROR, &own),
        ("retrieveEntity", StatusCode::OK, &own),
        ("retrieveEntity", StatusCode::NOT_FOUND, &own),
        ("retrieveEntity", StatusCode::INTERNAL_SERVER_ERROR, &own),
    ] {
        let source = Source::start("both", operation, status).await.of_rooms_and_halls();
        let mut asked_for = targets(2);
        asked_for[1].types = vec![HALL.parse().expect("a type")];
        let answers = forwarding(Some(vec![&source]), 10)
            .fetch_parts(&asked_for.iter().collect::<Vec<_>>(), TargetReader::Join)
            .await
            .expect("the source is asked");
        if operation == "queryEntity" {
            let sent: Vec<Vec<String>> = source.sent().into_iter().map(|request| request.types).collect();
            pretty_assertions::assert_eq!(sent, [vec![HALL, ROOM]], "one request names both types");
        }
        let said: Vec<(String, Vec<String>)> = answers
            .parts
            .iter()
            .map(|asked| {
                let mut types: Vec<String> = asked.types.iter().map(ToString::to_string).collect();
                types.sort_unstable();
                (asked.id.to_string(), types)
            })
            .collect();
        let expected: Vec<(String, Vec<String>)> = rooms(2)
            .into_iter()
            .zip(answered_by)
            .map(|(id, types)| (id, types.iter().map(ToString::to_string).collect()))
            .collect();
        pretty_assertions::assert_eq!(said, expected, "{operation} answered {status}");
        let held = answers.parts.iter().filter(|asked| asked.state.is_some()).count();
        pretty_assertions::assert_eq!(held, if status == StatusCode::OK { 2 } else { 0 }, "{operation} answered {status}");
        let is_failure = status == StatusCode::INTERNAL_SERVER_ERROR;
        pretty_assertions::assert_eq!(failed(&answers).is_empty(), !is_failure, "{operation} answered {status}");
    }
}

/// A hundred identifiers may be too long for one URL. The source is then sent them in
/// runs, and the parts of every run arrive.
#[tokio::test]
async fn a_page_too_long_for_one_url_is_answered_whole() {
    let source = Source::start("queried", "queryEntity", StatusCode::OK).await;
    let mut long = targets(100);
    for target in &mut long {
        target.id = format!("{}:{}", target.id, "x".repeat(150)).parse().expect("an identifier");
    }
    let asked_for: Vec<&SplitTarget> = long.iter().collect();
    let answers = forwarding(Some(vec![&source]), 1000)
        .fetch_parts(&asked_for, TargetReader::Filter)
        .await
        .expect("the source is asked");
    assert!(source.sent().len() > 1, "the identifiers of one page are more than one URL holds");
    let mut every: Vec<String> = long.iter().map(|target| target.id.to_string()).collect();
    every.sort_unstable();
    pretty_assertions::assert_eq!(answered(&answers), every);
    pretty_assertions::assert_eq!(answers.parts.len(), 100);
}

/// Clause 4.3.6.7: `federation.query.split_entities` decides where a request says
/// nothing.
#[test]
fn the_deployment_says_whether_linked_entities_are_split_where_a_request_does_not() {
    for (split_entities, by_default) in [
        (SplitEntitiesDefault::Split, SplitEntities::Split),
        (SplitEntitiesDefault::Complete, SplitEntities::Complete),
    ] {
        let config = FederationConfig {
            query: FederatedQueryConfig {
                split_entities,
                ..FederatedQueryConfig::default()
            },
            ..FederationConfig::default()
        };
        let forwarding = configured(Some(Vec::new()), &config);
        let resolved = [None, Some(true), Some(false)].map(|explicit| forwarding.split_entities(explicit));
        pretty_assertions::assert_eq!(resolved, [by_default, SplitEntities::Split, SplitEntities::Complete]);
    }
}
