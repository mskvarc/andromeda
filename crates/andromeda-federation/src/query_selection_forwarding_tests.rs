//! Purge Entities and EntityMap creation select their registrations as a read
//! does: every entity selector whole and the `datasetId` by clause 5.12, then
//! the context source filter, the Scope query and the geoquery (clauses 4.9,
//! 4.19, 5.6.21.4, 5.10.2.4, 5.14.4.4 and 5.14.5.4).

use crate::{
    FederationService,
    entity_map::{EntityMapQuery, ForwardEntityMapRequest},
    expanded_registration_filters::ExpandedRegistrationFilters,
    fixed_registration_store::{FixedRegistrationStore, NoLocalEntities, generous_geo_admission},
    local_source::LocalSource,
    mock_source::{endpoint, received},
    provision_purge::{ForwardPurgeRequest, ForwardedPurgeResult},
    request::{EntityMapInUse, TriggeringRequest},
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode};
use andromeda_ngsi_ld_query::{
    filter::Filter,
    geo::geo_constraint::GeoConstraint,
    name_stage::Written,
    projection::purge::{DatasetPurgeScope, PurgeMode},
};
use andromeda_ngsi_ld_request::query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters};
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};
use std::sync::Arc;
use url::form_urlencoded;
use wiremock::{
    Mock,
    MockServer,
    ResponseTemplate,
    matchers::{any, method, query_param},
};

/// The operation whose registration selection a test reads.
#[derive(Debug, Clone, Copy)]
enum Selecting {
    /// Purge Entities (clause 5.6.21).
    Purge,
    /// Create `EntityMap` for Query Entities (clause 5.14.4).
    EntityMap,
    /// Create `EntityMap` for Query Temporal Evolution of Entities (clause
    /// 5.14.5).
    TemporalEntityMap,
}

/// One registered source: its registration identifier, the members merged
/// into its registration, and the mock it answers from.
pub(crate) struct Source {
    /// The registration identifier.
    id: &'static str,
    /// The mock the source answers from.
    pub(crate) source: MockServer,
}

/// A source answering every request with 204, registered as `id` with
/// `extra` merged into a registration of `Vehicle` entities serving every
/// operation the tests select by.
pub(crate) async fn registered(id: &'static str, extra: &Value) -> (Source, ContextSourceRegistration) {
    // An unpooled server: a pooled one can still hold the requests another
    // test sent it, and these tests read every request a source received.
    let source = MockServer::builder().start().await;
    Mock::given(any()).respond_with(ResponseTemplate::new(204)).mount(&source).await;
    let mut document = json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(&source),
        "mode": "inclusive",
        "operations": ["purgeEntity", "createEntityMapQueryEntity", "createEntityMapQueryTemporal"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    });
    if let (Some(document), Some(extra)) = (document.as_object_mut(), extra.as_object()) {
        for (name, value) in extra {
            document.insert(name, value.clone());
        }
    }
    (Source { id, source }, sonic_rs::from_value(&document).expect("a valid registration"))
}

pub(crate) fn service(store: Arc<FixedRegistrationStore>) -> FederationService {
    let census = store.census();
    FederationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationDirectory>,
        store,
        census,
        Arc::new(NoLocalEntities),
        JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new("selecting-broker").expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &FederationConfig::default(),
    )
    .expect("the service builds")
}

/// The request context, naming the Context Source Property the filters read.
fn context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&json!({"sourceGroup": "https://example.org/sourceGroup"}).to_string()).expect("an admissible literal"))
}

/// What one selection did.
struct Contacted {
    /// The identifiers of the sources contacted, in registration order.
    reached: Vec<&'static str>,
    /// For each source in `reached`, the `scopeQ` values its requests carried.
    scope_queries: Vec<Vec<String>>,
    /// The specifications the store was asked with.
    asked: Vec<Vec<String>>,
}

/// Run `selecting` with `query` against `registrations`.
async fn contacted(selecting: Selecting, query: &str, registrations: Vec<(Source, ContextSourceRegistration)>) -> Contacted {
    let (sources, registrations): (Vec<Source>, Vec<ContextSourceRegistration>) = registrations.into_iter().unzip();
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    let service = service(Arc::clone(&store));
    let context = context();
    match selecting {
        Selecting::Purge => {
            let params: EntityQueryParameters = serde_urlencoded::from_str(query).expect("a valid entity query");
            let filters = expanded(&service, &context, params.csf.as_ref(), params.geo.0.as_ref()).await;
            // The `purge_dataset_scope` extension removes the instances of the `datasetId`s
            // the purge names.
            let mode = params.dataset_id.clone().map_or(PurgeMode::DeleteEntities, |named| PurgeMode::Drop {
                attributes: vec!["speed".parse().expect("a valid name")],
                dataset: DatasetPurgeScope::Named(named),
            });
            service
                .forward_purge(
                    &ContextTarget::Live,
                    ForwardPurgeRequest {
                        query: &params,
                        filters: &filters,
                        mode: &mode,
                        selected: &[],
                        query_string: query,
                        entity_map: EntityMapInUse::None,
                        context: &context,
                        triggering: TriggeringRequest::default(),
                    },
                )
                .await
                .expect("the purge is forwarded");
        }
        Selecting::EntityMap => {
            let params: EntityQueryParameters = serde_urlencoded::from_str(query).expect("a valid entity query");
            let filters = expanded(&service, &context, params.csf.as_ref(), params.geo.0.as_ref()).await;
            create_map(&service, EntityMapQuery::Entities(&params), &filters, &context).await;
        }
        Selecting::TemporalEntityMap => {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
            let filters = expanded(&service, &context, params.csf.as_ref(), params.geo.0.as_ref()).await;
            create_map(&service, EntityMapQuery::TemporalEntities(&params), &filters, &context).await;
        }
    }
    let mut reached = Vec::new();
    let mut scope_queries = Vec::new();
    for source in &sources {
        let requests = received(&source.source).await;
        if !requests.is_empty() {
            reached.push(source.id);
            scope_queries.push(
                requests
                    .iter()
                    .flat_map(|request| {
                        request
                            .url
                            .query_pairs()
                            .filter(|(name, _)| name == "scopeQ")
                            .map(|(_, value)| value.into_owned())
                    })
                    .collect(),
            );
        }
    }
    Contacted {
        reached,
        scope_queries,
        asked: store.asked_specifications(),
    }
}

async fn expanded(
    service: &FederationService,
    context: &ContextSpec,
    csf: Option<&Filter<Written>>,
    geo: Option<&GeoConstraint<Written>>,
) -> ExpandedRegistrationFilters {
    ExpandedRegistrationFilters::expand(service.engine(), context, csf, geo, generous_geo_admission())
        .await
        .expect("the filters expand")
}

async fn create_map(service: &FederationService, query: EntityMapQuery<'_>, filters: &ExpandedRegistrationFilters, context: &ContextSpec) {
    service
        .forward_entity_map_query(ForwardEntityMapRequest {
            query,
            filters,
            context,
            triggering: TriggeringRequest::default(),
        })
        .await
        .expect("the creation is forwarded");
}

/// Two sources told apart by the `sourceGroup` Context Source Property.
async fn grouped() -> Vec<(Source, ContextSourceRegistration)> {
    vec![
        registered("urn:ngsi-ld:csr:alpha", &json!({"https://example.org/sourceGroup": "alpha"})).await,
        registered("urn:ngsi-ld:csr:beta", &json!({"https://example.org/sourceGroup": "beta"})).await,
    ]
}

/// Two sources scoped to different cities and one declaring no scope.
async fn scoped() -> Vec<(Source, ContextSourceRegistration)> {
    vec![
        registered("urn:ngsi-ld:csr:madrid", &json!({"scope": ["/Madrid"]})).await,
        registered("urn:ngsi-ld:csr:berlin", &json!({"scope": ["/Berlin"]})).await,
        registered("urn:ngsi-ld:csr:unscoped", &json!({})).await,
    ]
}

/// Two sources located in different cities and one declaring no location.
async fn located() -> Vec<(Source, ContextSourceRegistration)> {
    vec![
        registered("urn:ngsi-ld:csr:madrid", &json!({"location": {"type": "Point", "coordinates": [-3.7, 40.4]}})).await,
        registered("urn:ngsi-ld:csr:berlin", &json!({"location": {"type": "Point", "coordinates": [13.4, 52.5]}})).await,
        registered("urn:ngsi-ld:csr:anywhere", &json!({})).await,
    ]
}

/// One source that every selection matches.
async fn single() -> Vec<(Source, ContextSourceRegistration)> {
    vec![registered("urn:ngsi-ld:csr:only", &json!({})).await]
}

/// Two sources registered for different datasets and one declaring none.
async fn dataset_bound() -> Vec<(Source, ContextSourceRegistration)> {
    vec![
        registered("urn:ngsi-ld:csr:a", &json!({"datasetId": ["urn:ngsi-ld:Dataset:a"]})).await,
        registered("urn:ngsi-ld:csr:b", &json!({"datasetId": ["urn:ngsi-ld:Dataset:b"]})).await,
        registered("urn:ngsi-ld:csr:undeclared", &json!({})).await,
    ]
}

const NEAR_MADRID: &str = "georel=near%3BmaxDistance%3D%3D100000&geometry=Point&coordinates=%5B-3.7%2C40.4%5D";

/// Clause 4.9: only the source whose Context Source Properties satisfy the
/// context source filter is contacted.
#[tokio::test]
async fn a_selection_contacts_only_the_sources_its_context_source_filter_admits() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { reached, .. } = contacted(selecting, "type=Vehicle&csf=sourceGroup%3D%3D%22alpha%22", grouped().await).await;
        pretty_assertions::assert_eq!(reached, vec!["urn:ngsi-ld:csr:alpha"], "{selecting:?}");
    }
}

/// Table 5.2.9-1 and clause 5.12: a source whose declared Scopes the Scope
/// query matches none of is not contacted; one declaring no `scope` may hold a
/// matching entity and is.
#[tokio::test]
async fn a_selection_contacts_the_sources_whose_scope_may_hold_a_scope_query_match() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { reached, scope_queries, .. } = contacted(selecting, "type=Vehicle&scopeQ=%2FMadrid", scoped().await).await;
        pretty_assertions::assert_eq!(reached, vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:unscoped"], "{selecting:?}");
        // Clause 4.3.6.7: without split entities the source applies the Scope
        // query, so a purge removes only what it matches there.
        pretty_assertions::assert_eq!(scope_queries, vec![vec!["/Madrid".to_owned()], vec!["/Madrid".to_owned()]], "{selecting:?}");
    }
}

/// Clauses 5.14.4.4 and 5.14.5.4: under split entities the Scope query is
/// applied to the merged entities and clause 5.12 compares no scope, so every
/// source matching the selectors is asked for its map, one declaring no
/// `scope` included.
#[tokio::test]
async fn a_split_entity_map_contacts_every_source_whatever_its_scope() {
    for selecting in [Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { reached, .. } = contacted(selecting, "type=Vehicle&scopeQ=%2FBarcelona&splitEntities=true", scoped().await).await;
        pretty_assertions::assert_eq!(
            reached,
            vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:berlin", "urn:ngsi-ld:csr:unscoped"],
            "{selecting:?}"
        );
    }
}

/// Clauses 4.3.6.1 and 5.10.2.4: a source located where no entity the
/// geoquery matches can be is not contacted; one declaring no location may
/// serve any area.
#[tokio::test]
async fn a_selection_contacts_only_the_sources_whose_location_may_hold_a_geoquery_match() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { reached, .. } = contacted(selecting, &format!("type=Vehicle&{NEAR_MADRID}"), located().await).await;
        pretty_assertions::assert_eq!(reached, vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:anywhere"], "{selecting:?}");
    }
}

/// Clause 5.12: a source registered for other datasets is not contacted; one
/// sharing the request's `datasetId` or declaring none is.
#[tokio::test]
async fn a_selection_contacts_only_the_sources_sharing_its_dataset_id_or_declaring_none() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { reached, .. } = contacted(selecting, "type=Vehicle&datasetId=urn%3Angsi-ld%3ADataset%3Aa", dataset_bound().await).await;
        pretty_assertions::assert_eq!(reached, vec!["urn:ngsi-ld:csr:a", "urn:ngsi-ld:csr:undeclared"], "{selecting:?}");
    }
}

/// Clauses 4.17 and 5.12: a disjunction of names reaches the registration
/// store whole, every name expanded, rather than leaving the type unread.
#[tokio::test]
async fn a_selection_asks_the_store_with_every_name_of_a_type_disjunction() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { asked, .. } = contacted(selecting, "type=Vehicle,Boat", single().await).await;
        pretty_assertions::assert_eq!(asked.len(), 1, "{selecting:?} asked the store {asked:?}");
        pretty_assertions::assert_eq!(asked[0].len(), 1, "{selecting:?} asked the store {asked:?}");
        let specification = &asked[0][0];
        assert!(specification.contains(")], [EntityTypeIri("), "{selecting:?}: {specification}");
        assert!(
            specification.contains("https://uri.etsi.org/ngsi-ld/default-context/Vehicle")
                && specification.contains("https://uri.etsi.org/ngsi-ld/default-context/Boat"),
            "{selecting:?}: {specification}"
        );
    }
}

/// Clauses 4.17 and 5.12: a conjunction reaches the registration store as a
/// conjunction, which an `EntityInfo` meets only by listing every named type.
#[tokio::test]
async fn a_selection_asks_the_store_with_a_type_conjunction_whole() {
    for selecting in [Selecting::Purge, Selecting::EntityMap, Selecting::TemporalEntityMap] {
        let Contacted { asked, .. } = contacted(selecting, "type=%28Home%3BVehicle%29", single().await).await;
        let specification = asked.concat().concat();
        assert!(
            specification.contains("\"), EntityTypeIri(") && !specification.contains("], ["),
            "{selecting:?}: {specification}"
        );
        assert!(
            specification.contains("https://uri.etsi.org/ngsi-ld/default-context/Home")
                && specification.contains("https://uri.etsi.org/ngsi-ld/default-context/Vehicle"),
            "{selecting:?}: {specification}"
        );
    }
}

/// Clause 5.2.33: the entity selectors of a query body are a union, so an
/// `EntityMap` created from one asks the store with each selector on its own
/// rather than with the cross product of their flattened members.
#[tokio::test]
async fn an_entity_map_from_a_query_body_asks_the_store_with_each_selector() {
    let mut params: EntityQueryParameters = serde_urlencoded::from_str("type=Vehicle,Boat&id=urn:ngsi-ld:A,urn:ngsi-ld:B").expect("a valid entity query");
    params.entity_selectors = vec![
        serde_urlencoded::from_str::<EntityQueryParameters>("type=Vehicle&id=urn:ngsi-ld:A")
            .expect("a valid selector")
            .selectors()
            .into_owned()
            .remove(0),
        serde_urlencoded::from_str::<EntityQueryParameters>("type=Boat&id=urn:ngsi-ld:B")
            .expect("a valid selector")
            .selectors()
            .into_owned()
            .remove(0),
    ];
    let (_, registration) = registered("urn:ngsi-ld:csr:only", &json!({})).await;
    let store = Arc::new(FixedRegistrationStore::new(vec![registration]));
    let service = service(Arc::clone(&store));
    let context = context();
    create_map(&service, EntityMapQuery::Entities(&params), &ExpandedRegistrationFilters::default(), &context).await;
    let asked = store.asked_specifications();
    pretty_assertions::assert_eq!(asked.len(), 1, "the store was asked {asked:?}");
    pretty_assertions::assert_eq!(asked[0].len(), 2, "the store was asked {asked:?}");
    let (vehicle, boat) = (&asked[0][0], &asked[0][1]);
    assert!(
        vehicle.contains("default-context/Vehicle") && vehicle.contains("urn:ngsi-ld:A") && !vehicle.contains("urn:ngsi-ld:B"),
        "{vehicle}"
    );
    assert!(
        boat.contains("default-context/Boat") && boat.contains("urn:ngsi-ld:B") && !boat.contains("urn:ngsi-ld:A"),
        "{boat}"
    );
}

/// The purges a source registered for `entities` gets for `query`, sorted, or none
/// where it is not contacted. The client writes `acting`, what a purge has beside a
/// query, after `query`.
async fn purged(entities: &Value, query: &str, acting: &str) -> Vec<String> {
    purged_under(&json!({"information": [{"entities": entities}]}), query, acting).await
}

/// What the `drop` or `keep` in `acting` makes of a purge.
fn purge_mode(acting: &str) -> PurgeMode {
    let named = |parameter: &str| {
        let (_, list) = form_urlencoded::parse(acting.as_bytes()).find(|(name, _)| name == parameter)?;
        Some(list.split(',').map(|name| name.parse().expect("a valid name")).collect())
    };
    let dataset = DatasetPurgeScope::Unfiltered;
    match (named("drop"), named("keep")) {
        (Some(attributes), _) => PurgeMode::Drop { attributes, dataset },
        (None, Some(attributes)) => PurgeMode::Keep { attributes, dataset },
        (None, None) => PurgeMode::DeleteEntities,
    }
}

/// The purges a source registered with the members `registered_as` gets, as
/// [`purged`] gives them.
async fn purged_under(registered_as: &Value, query: &str, acting: &str) -> Vec<String> {
    let mut sent = purged_in_turn(registered_as, query, acting).await;
    sent.sort_unstable();
    sent
}

/// The purges [`purged_under`] gives, in the order they arrive.
async fn purged_in_turn(registered_as: &Value, query: &str, acting: &str) -> Vec<String> {
    let (source, registration) = registered("urn:ngsi-ld:ContextSourceRegistration:1", registered_as).await;
    let results = purge_at(vec![registration], query, acting).await;
    let sent = received_purges(&source).await;
    pretty_assertions::assert_eq!(results.len(), sent.len(), "one result for each purge");
    sent
}

/// What the purge of `query` and `acting` comes to at each of `registrations`.
pub(crate) async fn purge_at(registrations: Vec<ContextSourceRegistration>, query: &str, acting: &str) -> Vec<ForwardedPurgeResult> {
    purge_under(registrations, query, acting, EntityMapInUse::None).await
}

/// What the same purge comes to under `entity_map`.
pub(crate) async fn purge_under(
    registrations: Vec<ContextSourceRegistration>,
    query: &str,
    acting: &str,
    entity_map: EntityMapInUse<'_>,
) -> Vec<ForwardedPurgeResult> {
    purge_through(&service(Arc::new(FixedRegistrationStore::new(registrations))), query, acting, entity_map).await
}

/// What the same purge of `service` comes to at the registrations it holds.
pub(crate) async fn purge_through(service: &FederationService, query: &str, acting: &str, entity_map: EntityMapInUse<'_>) -> Vec<ForwardedPurgeResult> {
    let context = ContextSpec::none();
    let params: EntityQueryParameters = serde_urlencoded::from_str(query).expect("a valid entity query");
    let filters = expanded(service, &context, None, None).await;
    let request = ForwardPurgeRequest {
        query: &params,
        filters: &filters,
        mode: &purge_mode(acting),
        selected: &[],
        query_string: &format!("{query}{acting}"),
        entity_map,
        context: &context,
        triggering: TriggeringRequest::default(),
    };
    service.forward_purge(&ContextTarget::Live, request).await.expect("the purge is forwarded")
}

/// The queries of the purges `source` received, decoded, in the order they arrived.
async fn received_purges(source: &Source) -> Vec<String> {
    let decoded = |request: &wiremock::Request| {
        let pairs = request.url.query_pairs().map(|(name, value)| format!("{name}={value}"));
        pairs.collect::<Vec<_>>().join("&")
    };
    received(&source.source).await.iter().map(decoded).collect()
}

/// Clauses 4.3.6.1 and 5.6.21.4: a purge names the entities the registration covers
/// alone, by its types, identifiers and patterns, one purge for each constraint its
/// entries are under, and carries every other parameter as the client wrote it.
#[tokio::test]
async fn a_purge_names_only_what_the_registration_covers() {
    let vehicle = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    let bus = "https://uri.etsi.org/ngsi-ld/default-context/Bus";
    for (entities, query, acting, expected) in [
        (
            json!([{"type": vehicle}]),
            "type=Vehicle&q=speed%3E5",
            "&drop=speed&local=false",
            vec!["type=Vehicle&drop=speed&q=speed>5"],
        ),
        (
            json!([{"type": vehicle, "idPattern": "urn:v:.*"}]),
            "type=Vehicle",
            "",
            vec!["type=Vehicle&idPattern=urn:v:.*"],
        ),
        (json!([{"type": vehicle, "id": "urn:v:1"}]), "type=Vehicle", "", vec!["id=urn:v:1&type=Vehicle"]),
        (
            json!([{"type": vehicle, "id": "urn:v:1"}]),
            "type=Vehicle&idPattern=urn:v:.*",
            "",
            vec!["id=urn:v:1&type=Vehicle"],
        ),
        (json!([{"type": vehicle}]), "type=Vehicle,Bus", "", vec!["type=Vehicle"]),
        (json!([{"type": vehicle}]), "q=speed%3E5", "", vec!["type=Vehicle&q=speed>5"]),
        (
            json!([{"type": vehicle, "idPattern": "urn:v:.*"}, {"type": bus, "idPattern": "urn:b:.*"}]),
            "type=Vehicle,Bus",
            "&keep=speed",
            vec!["type=Bus&idPattern=urn:b:.*&keep=speed", "type=Vehicle&idPattern=urn:v:.*&keep=speed"],
        ),
        (
            json!([{"type": vehicle, "idPattern": "urn:v:.*"}]),
            "type=Vehicle&id=urn:v:1,urn:w:1",
            "",
            vec!["id=urn:v:1&type=Vehicle"],
        ),
        (json!([{"type": vehicle, "id": "urn:v:1"}]), "type=Vehicle&idPattern=urn:w:.*", "", vec![]),
    ] {
        pretty_assertions::assert_eq!(purged(&entities, query, acting).await, expected, "{entities} {query}{acting}");
    }
}

/// Clause 4.3.6.1: a source is asked for the named `datasetId`s its registration lists
/// alone, and isn't asked where it lists none of them. A purge that names none says so to
/// every source.
#[tokio::test]
async fn a_purge_names_only_the_datasets_the_registration_lists() {
    let listing = |datasets: &[&str]| json!({"information": [{"entities": [{"type": default_name("Vehicle")}]}], "datasetId": datasets});
    for (registered_as, asked, expected) in [
        (
            listing(&["urn:d:1"]),
            "&datasetId=urn:d:1,urn:d:2",
            vec!["type=Vehicle&drop=speed&datasetId=urn:d:1"],
        ),
        (
            listing(&["@none", "urn:d:2"]),
            "&datasetId=urn:d:1,urn:d:2,@none",
            vec!["type=Vehicle&drop=speed&datasetId=urn:d:2,@none"],
        ),
        (listing(&["urn:d:3"]), "&datasetId=urn:d:1,urn:d:2", vec![]),
        (
            json!({}),
            "&datasetId=urn:d:1,urn:d:2",
            vec!["type=Vehicle&drop=speed&datasetId=urn:d:1,urn:d:2"],
        ),
        (listing(&["urn:d:1"]), "", vec!["type=Vehicle&drop=speed"]),
    ] {
        let sent = purged_under(&registered_as, &format!("type=Vehicle{asked}"), "&drop=speed").await;
        pretty_assertions::assert_eq!(sent, expected, "{registered_as} {asked}");
    }
}

/// Clause 4.3.6.7: the identifiers a registration narrows a purge to can be more than
/// one URL holds, and are then named by several purges, each once.
#[tokio::test]
async fn the_identifiers_a_purge_is_narrowed_to_are_spread_over_urls_that_fit() {
    let ids: Vec<String> = (100..400).map(|number| format!("urn:ngsi-ld:Vehicle:{}{number}", "x".repeat(40))).collect();
    let entries: Vec<_> = ids
        .iter()
        .map(|id| json!({"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle", "id": id}))
        .collect();
    let sent = purged(&json!(entries), "type=Vehicle&q=speed%3E5", "").await;
    assert!(sent.len() > 1, "{}", sent.len());
    let mut named = Vec::new();
    for query in &sent {
        let list = query.strip_prefix("id=").and_then(|rest| rest.strip_suffix("&type=Vehicle&q=speed>5"));
        named.extend(list.expect("the identifiers of one run").split(',').map(str::to_owned));
    }
    named.sort_unstable();
    pretty_assertions::assert_eq!(named, ids);
}

/// Clause 4.3.6.1: a purge names every type the registration declares, however long
/// their names are together, each in one purge.
#[tokio::test]
async fn the_types_a_purge_is_narrowed_to_are_spread_over_urls_that_fit() {
    let types: Vec<String> = (100..300).map(|number| format!("https://example.org/{}{number}", "t".repeat(40))).collect();
    let sent = purged(&json!([{"type": types}]), "q=speed%3E5", "").await;
    assert!(sent.len() > 1, "{}", sent.len());
    let mut named = Vec::new();
    for query in &sent {
        let list = query.strip_prefix("type=").and_then(|rest| rest.strip_suffix("&q=speed>5"));
        named.extend(list.expect("the types of one purge").split(',').map(str::to_owned));
    }
    named.sort_unstable();
    pretty_assertions::assert_eq!(named, types);
}

/// What a client wrote is not the broker's to cut, so a purge it makes longer than any
/// budget is sent once, whole, for its source to take or refuse.
#[tokio::test]
async fn a_purge_that_fits_no_url_is_sent_whole() {
    let long = "x".repeat(9_000);
    let entities = json!([{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}, {"type": "https://uri.etsi.org/ngsi-ld/default-context/Bus"}]);
    let sent = purged(&entities, &format!("type=Vehicle,Bus&q=brand==%22{long}%22"), "").await;
    pretty_assertions::assert_eq!(sent, [format!("type=Vehicle,Bus&q=brand==\"{long}\"")]);
}

/// Clauses 4.3.6.1 and 5.6.21.4: a source gives up only the Attributes a block of its
/// registration declares. A `keep` asks for every other Attribute to go, so there it is
/// the `drop` of the declared ones it leaves out, and a purge that comes to nothing isn't
/// sent.
#[tokio::test]
async fn a_purge_deletes_only_the_attributes_a_block_declares() {
    let vehicle = json!([{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]);
    let name = |term: &str| format!("https://uri.etsi.org/ngsi-ld/default-context/{term}");
    let speed = json!({"information": [{"entities": vehicle, "propertyNames": [name("speed")]}]});
    let two = json!({"information": [{"entities": vehicle, "propertyNames": [name("speed")], "relationshipNames": [name("parkedAt")]}]});
    let apart = json!({"information": [
        {"entities": vehicle, "propertyNames": [name("speed")]},
        {"entities": vehicle, "propertyNames": [name("brand")]},
    ]});
    let whole = json!({"information": [{"entities": vehicle}]});
    for (registered_as, acting, expected) in [
        (&speed, "&drop=owner", vec![]),
        (&speed, "&drop=speed", vec!["type=Vehicle&drop=speed"]),
        (&speed, "&drop=owner,speed", vec!["type=Vehicle&drop=speed"]),
        (&speed, "&keep=speed", vec![]),
        (&speed, "&keep=owner", vec!["type=Vehicle&drop=speed"]),
        (&two, "&drop=parkedAt,owner", vec!["type=Vehicle&drop=parkedAt"]),
        (&two, "&keep=speed", vec!["type=Vehicle&drop=parkedAt"]),
        (&two, "&keep=owner", vec!["type=Vehicle&drop=speed,parkedAt"]),
        (&apart, "&drop=speed,brand,owner", vec!["type=Vehicle&drop=speed,brand"]),
        (&apart, "&keep=owner", vec!["type=Vehicle&drop=speed,brand"]),
        (&apart, "&keep=brand", vec!["type=Vehicle&drop=speed"]),
        (&whole, "&drop=owner", vec!["type=Vehicle&drop=owner"]),
        (&whole, "&keep=owner", vec!["type=Vehicle&keep=owner"]),
        (&speed, "", vec!["type=Vehicle"]),
    ] {
        pretty_assertions::assert_eq!(purged_under(registered_as, "type=Vehicle", acting).await, expected, "{registered_as} {acting}");
    }
}

/// Clause 5.6.21.4 selects the entities before it deletes, and a source selects again
/// for each purge. So the purge that deletes what a filter reads goes out once the
/// others are answered.
#[tokio::test]
async fn a_purge_that_deletes_what_a_filter_reads_goes_last() {
    let vehicle = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    let name = |term: &str| format!("https://uri.etsi.org/ngsi-ld/default-context/{term}");
    let overlapping = json!({"information": [
        {"entities": [{"type": vehicle, "id": "urn:v:1"}], "propertyNames": [name("speed")]},
        {"entities": [{"type": vehicle}], "propertyNames": [name("brand")]},
    ]});
    let of_speed = |filter: &str| format!("id=urn:v:1&type=Vehicle&drop=speed&{filter}");
    let of_brand = |filter: &str| format!("type=Vehicle&drop=brand&{filter}");
    for (filter, first, last) in [
        ("q=speed>5", of_brand("q=speed>5"), of_speed("q=speed>5")),
        ("q=brand==1", of_speed("q=brand==1"), of_brand("q=brand==1")),
        ("attrs=speed", of_brand("attrs=speed"), of_speed("attrs=speed")),
        ("attrs=brand", of_speed("attrs=brand"), of_brand("attrs=brand")),
    ] {
        for acting in ["&drop=speed,brand", "&keep=owner"] {
            let query = format!("type=Vehicle&{filter}");
            let sent = purged_in_turn(&overlapping, &query, acting).await;
            pretty_assertions::assert_eq!(sent, [first.clone(), last.clone()], "{query}{acting}");
        }
    }
}

/// The IRI of `term` in the default context.
pub(crate) fn default_name(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/default-context/{term}")
}

/// Clause 5.6.21.4: where several purges of one source delete the same of what a filter
/// reads, the first of them hides the entities from the others. They then delete that alone,
/// and whatever else goes went before them. The system Attributes of clause 4.8 are none a
/// purge deletes, so a filter on one changes nothing.
#[tokio::test]
async fn what_a_filter_reads_goes_in_purges_of_its_own_where_a_source_gets_several() {
    let block = |entity_type: &str, names: &[&str]| {
        let names: Vec<String> = names.iter().map(|name| default_name(name)).collect();
        let entities = json!([{"type": default_name(entity_type)}]);
        if names.is_empty() {
            json!({"entities": entities})
        } else {
            json!({"entities": entities, "propertyNames": names})
        }
    };
    let named = &["speed", "brand"][..];
    for (of_vehicles, filter, acting, expected) in [
        (
            named,
            "q=speed>5",
            "&drop=speed,brand",
            vec!["type=Vehicle&drop=brand", "type=Bus&drop=speed", "type=Vehicle&drop=speed"],
        ),
        (
            named,
            "q=speed>5",
            "&keep=owner",
            vec!["type=Vehicle&drop=brand", "type=Bus&drop=speed", "type=Vehicle&drop=speed"],
        ),
        // A registration that declares no names gives up whatever isn't kept.
        (
            &[],
            "q=speed>5",
            "&keep=owner",
            vec!["type=Vehicle&keep=owner,speed", "type=Bus&drop=speed", "type=Vehicle&drop=speed"],
        ),
        (named, "q=owner==1", "&keep=owner", vec!["type=Bus&drop=speed", "type=Vehicle&drop=speed,brand"]),
        (
            named,
            "q=modifiedAt<2026-01-01T00:00:00Z",
            "&keep=owner",
            vec!["type=Bus&drop=speed", "type=Vehicle&drop=speed,brand"],
        ),
    ] {
        let of_vehicles = json!({"information": [block("Vehicle", of_vehicles)]});
        let (source, of_vehicles) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &of_vehicles).await;
        // The other registration writes the endpoint of the same source with the API base.
        let of_buses = json!({"information": [block("Bus", &["speed"])], "endpoint": format!("{}ngsi-ld/v1", endpoint(&source.source))});
        let (_, of_buses) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &of_buses).await;
        let query = format!("type=Vehicle,Bus&{filter}");
        let results = purge_at(vec![of_vehicles, of_buses], &query, acting).await;
        pretty_assertions::assert_eq!(results.len(), expected.len(), "{query}{acting}");
        let mut sent = received_purges(&source).await;
        let first_turn = expected.len() - 2;
        if let Some(together) = sent.get_mut(first_turn..) {
            together.sort_unstable();
        }
        let expected: Vec<String> = expected.into_iter().map(|purge| format!("{purge}&{filter}")).collect();
        pretty_assertions::assert_eq!(sent, expected, "{query}{acting}");
    }
}

/// A source that gets one such purge alone is sent it whole, whatever another gets.
#[tokio::test]
async fn a_purge_that_shares_no_source_is_not_split() {
    let entities = json!([{"type": default_name("Vehicle")}]);
    let named = json!({"information": [{"entities": entities, "propertyNames": [default_name("speed")]}]});
    let (one, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &named).await;
    let (other, of_all) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &json!({"information": [{"entities": entities}]})).await;
    purge_at(vec![of_speed, of_all], "type=Vehicle&q=speed>5", "&drop=speed,brand").await;
    pretty_assertions::assert_eq!(received_purges(&one).await, ["type=Vehicle&drop=speed&q=speed>5"]);
    pretty_assertions::assert_eq!(received_purges(&other).await, ["type=Vehicle&drop=speed,brand&q=speed>5"]);
}

/// Were the filtered Attribute deleted after another purge failed, a repeat of the
/// request would select nothing and answer that everything is purged. So its purge is
/// held back at that source, by tenant and endpoint, and fails as the other did.
#[tokio::test]
async fn a_purge_of_what_a_filter_reads_is_held_back_behind_a_failed_one() {
    let entities = json!([{"type": default_name("Vehicle")}]);
    let of = |term: &str| json!([{"entities": entities, "propertyNames": [default_name(term)]}]);
    let (failing, of_brand) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": of("brand")})).await;
    let brand = Mock::given(query_param("drop", "brand"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1);
    brand.mount(&failing.source).await;
    let beside = json!({"information": of("speed"), "endpoint": endpoint(&failing.source)});
    let (_, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
    let (sound, elsewhere) = registered("urn:ngsi-ld:ContextSourceRegistration:3", &json!({"information": of("speed")})).await;
    let results = purge_at(vec![of_brand, of_speed, elsewhere], "type=Vehicle&q=speed>5", "&drop=speed,brand").await;
    pretty_assertions::assert_eq!(received_purges(&failing).await, ["type=Vehicle&drop=brand&q=speed>5"]);
    pretty_assertions::assert_eq!(received_purges(&sound).await, ["type=Vehicle&drop=speed&q=speed>5"]);
    let mut answered: Vec<(&str, u16)> = results
        .iter()
        .map(|sent| (sent.result.registration_id.as_str(), sent.result.status()))
        .collect();
    answered.sort_unstable();
    pretty_assertions::assert_eq!(
        answered,
        [
            ("urn:ngsi-ld:ContextSourceRegistration:1", 503),
            ("urn:ngsi-ld:ContextSourceRegistration:2", 503),
            ("urn:ngsi-ld:ContextSourceRegistration:3", 204),
        ]
    );
}

/// Two registrations of one source are never taken to delete the same: here each has a
/// `datasetId` of its own, so the brand the first left isn't the one the second deletes.
#[tokio::test]
async fn a_purge_waits_for_a_failed_one_of_another_dataset() {
    let (vehicle, brand, speed) = (default_name("Vehicle"), default_name("brand"), default_name("speed"));
    let of = |names: &[&String]| json!([{"entities": [{"type": vehicle}], "propertyNames": names}]);
    let first = json!({"information": of(&[&brand]), "datasetId": ["urn:d:1"]});
    let (source, of_first) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &first).await;
    let failed = Mock::given(query_param("datasetId", "urn:d:1")).respond_with(ResponseTemplate::new(503));
    failed.with_priority(1).mount(&source.source).await;
    let second = json!({"information": of(&[&brand, &speed]), "datasetId": ["urn:d:2"], "endpoint": endpoint(&source.source)});
    let (_, of_second) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &second).await;
    let query = "type=Vehicle&q=speed>5&datasetId=urn:d:1,urn:d:2";
    purge_at(vec![of_first, of_second], query, "&drop=brand,speed").await;
    pretty_assertions::assert_eq!(received_purges(&source).await, ["type=Vehicle&drop=brand&q=speed>5&datasetId=urn:d:1"]);
}

/// Under one registration a purge that deletes all another failed to delete leaves nothing
/// of an entity both name.
#[tokio::test]
async fn a_purge_does_not_wait_for_a_failed_one_that_deletes_less() {
    let block = |entity_type: &str, terms: &[&str]| {
        let names: Vec<String> = terms.iter().map(|term| default_name(term)).collect();
        json!({"entities": [{"type": default_name(entity_type)}], "propertyNames": names})
    };
    let information = json!([block("Bus", &["brand"]), block("Vehicle", &["brand", "speed"])]);
    let (source, registration) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": information})).await;
    let failed = Mock::given(query_param("type", "Bus")).respond_with(ResponseTemplate::new(503));
    failed.with_priority(1).mount(&source.source).await;
    purge_at(vec![registration], "type=Vehicle,Bus&q=speed>5", "&drop=brand,speed").await;
    pretty_assertions::assert_eq!(
        received_purges(&source).await,
        ["type=Bus&drop=brand&q=speed>5", "type=Vehicle&drop=brand,speed&q=speed>5"]
    );
}

/// Where a purge is taken apart, its second part waits for the first as for any other: with
/// the speed gone, a repeat of the request wouldn't find the brand that is left.
#[tokio::test]
async fn the_second_part_of_a_purge_is_held_back_behind_a_failed_first() {
    let block = |entity_type: &str, ids: &[&str], terms: &[&str]| {
        let names: Vec<String> = terms.iter().map(|term| default_name(term)).collect();
        let entities: Vec<Value> = ids.iter().map(|id| json!({"type": default_name(entity_type), "id": id})).collect();
        json!({"entities": entities, "propertyNames": names})
    };
    let information = json!([
        block("Vehicle", &["urn:v:1", "urn:v:2"], &["brand", "speed"]),
        block("Bus", &["urn:v:2"], &["speed"]),
        block("Tram", &["urn:t:1"], &["speed"]),
    ]);
    let (source, registration) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": information})).await;
    let brand = Mock::given(query_param("drop", "brand")).respond_with(ResponseTemplate::new(503));
    brand.with_priority(1).mount(&source.source).await;
    purge_at(vec![registration], "type=Vehicle,Bus,Tram&q=speed>5", "&drop=brand,speed").await;
    pretty_assertions::assert_eq!(
        received_purges(&source).await,
        [
            "id=urn:v:1,urn:v:2&type=Vehicle&drop=brand&q=speed>5",
            "id=urn:t:1&type=Tram&drop=speed&q=speed>5"
        ]
    );
}

/// A 207 with errors leaves something undone as a failure does, so the filtered Attribute
/// stays too. A 207 without errors leaves nothing, and one whose body can't be read is a
/// failure.
#[tokio::test]
async fn a_purge_of_what_a_filter_reads_is_held_back_behind_a_partial_one() {
    let entities = json!([{"type": default_name("Vehicle")}]);
    let of = |term: &str| json!([{"entities": entities, "propertyNames": [default_name(term)]}]);
    let left = json!({"entityId": "urn:v:2", "error": {"type": "https://uri.etsi.org/ngsi-ld/errors/BadGateway", "title": "Bad gateway", "status": 502}});
    let (brand, speed) = ("type=Vehicle&drop=brand&q=speed>5", "type=Vehicle&drop=speed&q=speed>5");
    for (body, expected_status, expected_sent) in [
        (json!({"success": ["urn:v:1"], "errors": [left]}), [(1, 207), (2, 502)], vec![brand]),
        (json!({"success": ["urn:v:1"], "errors": []}), [(1, 207), (2, 204)], vec![brand, speed]),
        (json!({"purged": 1}), [(1, 502), (2, 502)], vec![brand]),
    ] {
        let (source, of_brand) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": of("brand")})).await;
        let partial = Mock::given(query_param("drop", "brand"))
            .respond_with(ResponseTemplate::new(207).set_body_raw(body.to_string(), "application/json"))
            .with_priority(1);
        partial.mount(&source.source).await;
        let beside = json!({"information": of("speed"), "endpoint": endpoint(&source.source)});
        let (_, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
        let results = purge_at(vec![of_brand, of_speed], "type=Vehicle&q=speed>5", "&drop=speed,brand").await;
        pretty_assertions::assert_eq!(received_purges(&source).await, expected_sent, "{body}");
        let mut answered: Vec<(String, u16)> = results
            .iter()
            .map(|sent| (sent.result.registration_id.to_string(), sent.result.status()))
            .collect();
        answered.sort_unstable();
        let expected = expected_status.map(|(number, status)| (format!("urn:ngsi-ld:ContextSourceRegistration:{number}"), status));
        pretty_assertions::assert_eq!(answered, expected, "{body}");
        let purged = results.iter().filter_map(ForwardedPurgeResult::batch_result).flat_map(|result| &result.success);
        // The brand of the Vehicle is gone, and its speed with it only where that purge was sent.
        pretty_assertions::assert_eq!(purged.count(), expected_sent.len() - 1, "{body}");
    }
}

/// Table 5.2.16-1: `success` names the entities that were treated successfully, so one a
/// source purged under one registration isn't named while something of it is left under
/// another. A purge of other entities, or one that deletes entities whole, takes no part in
/// that.
#[tokio::test]
async fn an_entity_is_purged_once_nothing_the_client_deletes_is_left_of_it() {
    let vehicle = default_name("Vehicle");
    let of = |term: &str| json!([{"entities": [{"type": vehicle}], "propertyNames": [default_name(term)]}]);
    let result = |purged: &[&str], left: &[&str]| {
        let error = json!({"type": "https://uri.etsi.org/ngsi-ld/errors/InternalError", "title": "Internal error", "status": 500});
        let errors: Vec<Value> = left.iter().map(|id| json!({"entityId": id, "error": error})).collect();
        ResponseTemplate::new(207).set_body_raw(json!({"success": purged, "errors": errors}).to_string(), "application/json")
    };
    for (of_owner, purged) in [
        (result(&["urn:v:1"], &["urn:v:2"]), vec!["urn:v:1", "urn:v:1"]),
        (ResponseTemplate::new(503), vec![]),
        (ResponseTemplate::new(204), vec!["urn:v:1", "urn:v:2"]),
    ] {
        let (source, of_brand) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": of("brand")})).await;
        for (term, answer) in [("brand", result(&["urn:v:1", "urn:v:2"], &["urn:v:3"])), ("owner", of_owner)] {
            let purge = Mock::given(query_param("drop", term)).respond_with(answer).with_priority(1);
            purge.mount(&source.source).await;
        }
        let beside = json!({"information": of("owner"), "endpoint": endpoint(&source.source)});
        let (_, of_owner) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
        let results = purge_at(vec![of_brand, of_owner], "type=Vehicle", "&drop=brand,owner").await;
        pretty_assertions::assert_eq!(named_as_purged(&results), purged);
    }
}

/// The entities the sources report as purged, in order.
fn named_as_purged(results: &[ForwardedPurgeResult]) -> Vec<&str> {
    let purged = results.iter().filter_map(ForwardedPurgeResult::batch_result).flat_map(|result| &result.success);
    let mut purged: Vec<&str> = purged.map(Identifier::as_str).collect();
    purged.sort_unstable();
    purged
}

/// What a registration doesn't offer to purge is left at its source as what failed is, and
/// of an entity that went whole nothing is left, whatever another purge came to.
#[tokio::test]
async fn an_attribute_a_registration_does_not_offer_to_purge_is_left_of_an_entity() {
    let vehicle = default_name("Vehicle");
    let of = |term: &str| json!([{"entities": [{"type": vehicle}], "propertyNames": [default_name(term)]}]);
    for (acting, purged) in [("&drop=brand,owner", vec![]), ("", vec!["urn:v:1"])] {
        let (source, of_brand) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": of("brand")})).await;
        let answer = json!({"success": ["urn:v:1"], "errors": []}).to_string();
        let brand = Mock::given(method("DELETE")).respond_with(ResponseTemplate::new(207).set_body_raw(answer, "application/json"));
        brand.with_priority(1).mount(&source.source).await;
        let beside = json!({
            "information": of("owner"),
            "endpoint": endpoint(&source.source),
            "mode": "redirect",
            "operations": ["queryEntity"]
        });
        let (_, of_owner) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
        let results = purge_at(vec![of_brand, of_owner], "type=Vehicle", acting).await;
        pretty_assertions::assert_eq!(named_as_purged(&results), purged, "{acting}");
        pretty_assertions::assert_eq!(results.last().map(|sent| sent.result.status()), Some(409), "{acting}");
    }
}

/// A purge is held back only behind a failure that left something of its own entities
/// undone: not behind one of other entities, and not behind a registration that gives up
/// nothing the client deletes, whose context can't be loaded.
#[tokio::test]
async fn a_purge_is_not_held_back_behind_an_unrelated_failure() {
    let vehicle = default_name("Vehicle");
    let of = |term: &str, id: &str| json!([{"entities": [{"type": vehicle, "id": id}], "propertyNames": [default_name(term)]}]);
    let (source, of_brand) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": of("brand", "urn:v:1")})).await;
    let brand = Mock::given(query_param("drop", "brand"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1);
    brand.mount(&source.source).await;
    let beside = json!({"information": of("speed", "urn:v:2"), "endpoint": endpoint(&source.source)});
    let (_, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
    let unloadable = json!({
        "information": of("owner", "urn:v:2"),
        "endpoint": endpoint(&source.source),
        "contextSourceInfo": [{"key": "jsonldContext", "value": "https://unreachable.example.org/context.jsonld"}]
    });
    let (_, of_owner) = registered("urn:ngsi-ld:ContextSourceRegistration:3", &unloadable).await;
    let results = purge_at(vec![of_brand, of_speed, of_owner], "type=Vehicle&q=speed>5", "&drop=speed,brand").await;
    pretty_assertions::assert_eq!(
        received_purges(&source).await,
        ["id=urn:v:1&type=Vehicle&drop=brand&q=speed>5", "id=urn:v:2&type=Vehicle&drop=speed&q=speed>5"]
    );
    let mut answered: Vec<(&str, u16)> = results
        .iter()
        .map(|sent| (sent.result.registration_id.as_str(), sent.result.status()))
        .collect();
    answered.sort_unstable();
    pretty_assertions::assert_eq!(
        answered,
        [
            ("urn:ngsi-ld:ContextSourceRegistration:1", 503),
            ("urn:ngsi-ld:ContextSourceRegistration:2", 204)
        ]
    );
}

/// A purge of whole Entities leaves nothing behind that a filter could hide, so it waits
/// for no other one: not even for a registration of its source whose context can't be
/// loaded.
#[tokio::test]
async fn a_purge_of_whole_entities_is_never_held_back() {
    let information = json!([{"entities": [{"type": default_name("Vehicle")}]}]);
    let (source, sound) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": information})).await;
    let unloadable = json!({
        "information": information,
        "endpoint": endpoint(&source.source),
        "contextSourceInfo": [{"key": "jsonldContext", "value": "https://unreachable.example.org/context.jsonld"}]
    });
    let (_, unloadable) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &unloadable).await;
    let results = purge_at(vec![unloadable, sound], "type=Vehicle&q=speed>5", "").await;
    pretty_assertions::assert_eq!(received_purges(&source).await, ["type=Vehicle&q=speed>5"]);
    pretty_assertions::assert_eq!(results.iter().filter(|sent| sent.result.is_failure()).count(), 1);
}

/// A source registered for the Vehicles under `urn:b:`, which `operations` says what it
/// offers, and which answers a query with `answer`.
async fn registered_for_buses(operations: &[&str], answer: ResponseTemplate) -> (Source, ContextSourceRegistration) {
    let information = json!([{"entities": [{"type": default_name("Vehicle"), "idPattern": "urn:b:.*"}]}]);
    let (source, registration) = registered(
        "urn:ngsi-ld:ContextSourceRegistration:1",
        &json!({"information": information, "operations": operations}),
    )
    .await;
    Mock::given(method("GET")).respond_with(answer).with_priority(2).mount(&source.source).await;
    (source, registration)
}

/// An answer holding the Vehicles `ids`.
pub(crate) fn vehicles(ids: &[&str]) -> ResponseTemplate {
    entities(&ids.iter().map(|id| (*id, &["Vehicle"][..])).collect::<Vec<_>>())
}

/// An answer holding `entities`, each an identifier and its types.
pub(crate) fn entities(entities: &[(&str, &[&str])]) -> ResponseTemplate {
    let entities: Vec<Value> = entities.iter().map(|(id, types)| json!({"id": id, "type": types})).collect();
    ResponseTemplate::new(200).set_body_raw(json!(entities).to_string(), "application/json")
}

/// The method and the decoded query of every request `source` got, in order.
pub(crate) async fn asked(source: &Source) -> Vec<String> {
    let methods = received(&source.source).await.into_iter().map(|request| request.method.to_string());
    methods
        .zip(received_purges(source).await)
        .map(|(method, query)| format!("{method} {query}"))
        .collect()
}

/// Clause 4.3.6.1: where the client and the registration each have an `idPattern`, the
/// source is asked first, and the purge names the entities both match by their `id`. The
/// source here reads no pattern, so its answer is held to both.
#[tokio::test]
async fn a_purge_under_two_patterns_names_the_entities_both_match() {
    let query = "GET type=Vehicle&idPattern=urn:.:1&q=speed>5&limit=1000";
    for (held, purges) in [
        (
            &["urn:b:1", "urn:b:10", "urn:v:1", "urn:b:2"][..],
            vec!["DELETE id=urn:b:1,urn:b:10&type=Vehicle&drop=speed&q=speed>5"],
        ),
        (&["urn:v:1", "urn:b:2"], vec![]),
        (&[], vec![]),
    ] {
        let (source, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], vehicles(held)).await;
        let results = purge_at(vec![registration], "type=Vehicle&idPattern=urn:.:1&q=speed>5", "&drop=speed").await;
        pretty_assertions::assert_eq!(
            results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(),
            vec![204; purges.len()],
            "{held:?}"
        );
        let expected: Vec<String> = [query].into_iter().chain(purges).map(str::to_owned).collect();
        pretty_assertions::assert_eq!(asked(&source).await, expected, "{held:?}");
    }
}

/// Clause 5.5.9.1: the source holds what its last page says it does, so every page is read
/// before anything is deleted.
#[tokio::test]
async fn every_page_of_the_query_before_a_purge_is_read() {
    let first = vehicles(&["urn:b:1"]).insert_header("link", "</ngsi-ld/v1/entities?type=Vehicle&offset=1>; rel=\"next\"");
    let (source, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], first).await;
    Mock::given(method("GET"))
        .and(query_param("offset", "1"))
        .respond_with(vehicles(&["urn:b:2"]))
        .with_priority(1)
        .mount(&source.source)
        .await;
    purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
    let sent = asked(&source).await;
    pretty_assertions::assert_eq!(sent.last().map(String::as_str), Some("DELETE id=urn:b:1,urn:b:2&type=Vehicle"));
    pretty_assertions::assert_eq!(sent.len(), 3);
}

/// A source that can't be asked which entities both patterns match, or whose answer breaks
/// off, gets no purge at all, and one failure is reported. A 404 for something other than the
/// entities, such as the tenant, is one of these.
#[tokio::test]
async fn a_source_that_cannot_be_asked_for_the_entities_gets_no_purge() {
    let queried = &["purgeEntity", "queryEntity"][..];
    let broken = vehicles(&["urn:b:1"]).insert_header("link", "<https://elsewhere.example.org/entities>; rel=\"next\"");
    let page = |body: &str| ResponseTemplate::new(200).set_body_raw(body.to_owned(), "application/json");
    let no_tenant = json!({"type": "https://uri.etsi.org/ngsi-ld/errors/NonexistentTenant", "title": "No tenant"});
    let no_tenant = ResponseTemplate::new(404).set_body_raw(no_tenant.to_string(), "application/json");
    let ids: Vec<String> = (0..=10_000).map(|number| format!("urn:b:{number}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    for (operations, answer, status) in [
        (&["purgeEntity"][..], vehicles(&["urn:b:1"]), 422),
        (queried, ResponseTemplate::new(503), 503),
        (queried, no_tenant, 404),
        (queried, page(r#"{"detail":"no"}"#), 502),
        (queried, page(r#"[{"type":"Vehicle"}]"#), 502),
        (queried, broken, 502),
        (queried, vehicles(&ids), 502),
    ] {
        let (source, registration) = registered_for_buses(operations, answer).await;
        let results = purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
        pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [status]);
        let reported: Vec<&str> = results[0].reported_ids.iter().map(Identifier::as_str).collect();
        pretty_assertions::assert_eq!(reported, ["urn:ngsi-ld:ContextSourceRegistration:1"]);
        let purges = asked(&source).await.into_iter().filter(|request| request.starts_with("DELETE"));
        pretty_assertions::assert_eq!(purges.collect::<Vec<_>>(), Vec::<String>::new(), "{status}");
    }
}

/// Clause 6.3.17: a source warns that a source behind it didn't answer. What it named is
/// purged all the same, also where a filter reads what goes, and its registration is reported
/// for what it may have left out. That comes after what the purge itself came to, which is
/// what the client is told where only one of them can be.
#[tokio::test]
async fn a_source_that_warns_is_purged_of_what_it_named_and_reported() {
    for (acting, answer, purge) in [
        ("", 204, "DELETE id=urn:b:1&type=Vehicle&q=speed>5"),
        ("", 504, "DELETE id=urn:b:1&type=Vehicle&q=speed>5"),
        ("&drop=speed", 204, "DELETE id=urn:b:1&type=Vehicle&drop=speed&q=speed>5"),
        ("&drop=speed", 504, "DELETE id=urn:b:1&type=Vehicle&drop=speed&q=speed>5"),
    ] {
        let warned = vehicles(&["urn:b:1"]).insert_header("ngsild-warning", "199 broker-c \"no answer\"");
        let (source, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], warned).await;
        let purged = Mock::given(method("DELETE")).respond_with(ResponseTemplate::new(answer)).with_priority(1);
        purged.mount(&source.source).await;
        let results = purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*&q=speed>5", acting).await;
        let reported: Vec<(u16, &str)> = results
            .iter()
            .flat_map(|sent| sent.reported_ids.iter().map(|id| (sent.result.status(), id.as_str())))
            .collect();
        pretty_assertions::assert_eq!(reported, [(answer, "urn:b:1"), (502, "urn:ngsi-ld:ContextSourceRegistration:1")], "{acting}");
        pretty_assertions::assert_eq!(asked(&source).await.last().map(String::as_str), Some(purge), "{acting}");
    }
}

/// Clause 6.3.17: a source that holds none of the entities may answer 404 with no data, and a
/// loop leads back to a broker that purges what it holds itself. Neither leaves anything to
/// report.
#[tokio::test]
async fn a_source_that_holds_none_or_loops_is_reported_for_nothing() {
    // Beside a loop, a source that didn't answer still counts.
    let both = "199 - \"registration loop detected for urn:ngsi-ld:ContextSourceRegistration:9\", 199 - \"no answer\"";
    let (_, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], vehicles(&[]).insert_header("ngsild-warning", both)).await;
    pretty_assertions::assert_eq!(purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await.len(), 1);
    let looped = |answer: ResponseTemplate| {
        let warning = "199 - \"registration loop detected for urn:ngsi-ld:ContextSourceRegistration:9\"";
        answer.insert_header("ngsild-warning", warning)
    };
    let purge = "DELETE id=urn:b:1&type=Vehicle";
    for (answer, purges) in [
        (ResponseTemplate::new(404), vec![]),
        (looped(ResponseTemplate::new(404)), vec![]),
        (looped(vehicles(&["urn:b:1"])), vec![purge]),
    ] {
        let (source, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], answer).await;
        let results = purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
        pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), vec![204; purges.len()]);
        let sent = asked(&source).await.into_iter().filter(|request| request.starts_with("DELETE"));
        pretty_assertions::assert_eq!(sent.collect::<Vec<_>>(), purges);
    }
}

/// An entity the source may have left out still has its brand. Were the speed the filter
/// reads deleted of it under another registration, a repeat of the request wouldn't find it.
#[tokio::test]
async fn a_purge_of_what_a_filter_reads_waits_for_the_entities_a_source_left_out() {
    let vehicle = default_name("Vehicle");
    for (registered_as, sent_too) in [
        (json!({"type": vehicle}), None),
        (json!({"type": vehicle, "id": "urn:b:2"}), None),
        (
            json!({"type": vehicle, "id": "urn:b:1"}),
            Some("DELETE id=urn:b:1&type=Vehicle&drop=speed&q=speed>5"),
        ),
        (
            json!({"type": vehicle, "id": "urn:v:1"}),
            Some("DELETE id=urn:v:1&type=Vehicle&drop=speed&q=speed>5"),
        ),
    ] {
        let warned = vehicles(&["urn:b:1"]).insert_header("ngsild-warning", "199 broker-c \"no answer\"");
        let (source, mut of_brand) = registered_for_buses(&["purgeEntity", "queryEntity"], warned).await;
        let information = json!([{"entities": [{"type": vehicle, "idPattern": "urn:b:.*"}], "propertyNames": [default_name("brand")]}]);
        of_brand.coverage.information = sonic_rs::from_value(&information).expect("valid information");
        let beside = json!({
            "information": [{"entities": [registered_as], "propertyNames": [default_name("speed")]}],
            "endpoint": endpoint(&source.source)
        });
        let (_, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
        purge_at(vec![of_brand, of_speed], "type=Vehicle&idPattern=urn:.*&q=speed>5", "&drop=brand,speed").await;
        let purges = asked(&source).await.into_iter().filter(|request| request.starts_with("DELETE"));
        let expected: Vec<String> = ["DELETE id=urn:b:1&type=Vehicle&drop=brand&q=speed>5"]
            .into_iter()
            .chain(sent_too)
            .map(str::to_owned)
            .collect();
        pretty_assertions::assert_eq!(purges.collect::<Vec<_>>(), expected, "{registered_as}");
    }
}

/// The purges among the requests `source` got, sorted.
pub(crate) async fn purges_asked(source: &Source) -> Vec<String> {
    let mut purges: Vec<String> = asked(source).await.into_iter().filter(|request| request.starts_with("DELETE")).collect();
    purges.sort_unstable();
    purges
}

/// Every entity a source names goes whole by one purge, so what it left out keeps none of
/// them, and nothing waits for as long as the source warns.
#[tokio::test]
async fn what_a_source_left_out_keeps_no_purge_of_what_it_named() {
    let (vehicle, bus) = (default_name("Vehicle"), default_name("Bus"));
    let warned = |held: &[(&str, &[&str])]| entities(held).insert_header("ngsild-warning", "199 broker-c \"no answer\"");
    let block = |entity_type: &str, terms: &[&str]| {
        let names: Vec<String> = terms.iter().map(|term| default_name(term)).collect();
        json!({"entities": [{"type": entity_type, "idPattern": "urn:b:.*"}], "propertyNames": names})
    };
    for (first, second, purges) in [
        (
            &["speed"][..],
            &["speed"][..],
            vec!["id=urn:b:1&type=Vehicle&drop=speed", "id=urn:b:2&type=Bus&drop=speed"],
        ),
        (
            &["brand", "speed"],
            &["brand", "speed"],
            vec!["id=urn:b:1&type=Vehicle&drop=brand,speed", "id=urn:b:2&type=Bus&drop=brand,speed"],
        ),
        (
            &["speed"],
            &["brand", "speed"],
            vec!["id=urn:b:1&type=Vehicle&drop=speed", "id=urn:b:2&type=Bus&drop=brand,speed"],
        ),
    ] {
        let (source, mut registration) = registered_for_buses(&["purgeEntity", "queryEntity"], warned(&[("urn:b:1", &["Vehicle"])])).await;
        let buses = Mock::given(query_param("type", "Bus")).and(method("GET"));
        let buses = buses.respond_with(warned(&[("urn:b:2", &["Bus"])]));
        buses.with_priority(1).mount(&source.source).await;
        for (id, entity_type) in [("urn:b:1", "Vehicle"), ("urn:b:2", "Bus")] {
            let answer = json!({"success": [id], "errors": []}).to_string();
            let purged = Mock::given(method("DELETE")).and(query_param("type", entity_type));
            let purged = purged.respond_with(ResponseTemplate::new(207).set_body_raw(answer, "application/json"));
            purged.with_priority(1).mount(&source.source).await;
        }
        let information = json!([block(&vehicle, first), block(&bus, second)]);
        registration.coverage.information = sonic_rs::from_value(&information).expect("valid information");
        let results = purge_at(vec![registration], "type=Vehicle,Bus&idPattern=urn:.*&q=speed>5", "&drop=brand,speed").await;
        pretty_assertions::assert_eq!(named_as_purged(&results), ["urn:b:1", "urn:b:2"], "{information}");
        pretty_assertions::assert_eq!(results.iter().filter(|sent| sent.result.is_failure()).count(), 1, "{information}");
        let expected: Vec<String> = purges.iter().map(|purge| format!("DELETE {purge}&q=speed>5")).collect();
        pretty_assertions::assert_eq!(purges_asked(&source).await, expected, "{information}");
    }
}

/// A purge that waits for one whose entities couldn't be asked for waits only where the two
/// may name an entity, and never for one that its registration doesn't offer: no repeat of
/// the request changes that, and each reports it.
#[tokio::test]
async fn a_purge_waits_for_a_failed_query_only_where_an_entity_may_be_the_same() {
    let vehicle = default_name("Vehicle");
    let queried = &["purgeEntity", "queryEntity"][..];
    for (operations, id, is_sent) in [
        (queried, "urn:b:1", false),
        (queried, "urn:v:1", true),
        (&["purgeEntity"], "urn:b:1", true),
        (&["queryEntity"], "urn:b:1", true),
    ] {
        let (source, mut of_brand) = registered_for_buses(operations, ResponseTemplate::new(503)).await;
        of_brand.access.mode = Some(ForwardingMode::Redirect);
        let information = json!([{"entities": [{"type": vehicle, "idPattern": "urn:b:.*"}], "propertyNames": [default_name("brand")]}]);
        of_brand.coverage.information = sonic_rs::from_value(&information).expect("valid information");
        let beside = json!({
            "information": [{"entities": [{"type": vehicle, "id": id}], "propertyNames": [default_name("speed")]}],
            "endpoint": endpoint(&source.source)
        });
        let (_, of_speed) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
        let results = purge_at(vec![of_brand, of_speed], "type=Vehicle&idPattern=urn:.*&q=speed>5", "&drop=brand,speed").await;
        let sent = [format!("DELETE id={id}&type=Vehicle&drop=speed&q=speed>5")];
        pretty_assertions::assert_eq!(purges_asked(&source).await, if is_sent { &sent[..] } else { &[] }, "{operations:?} {id}");
        assert!(results.iter().any(|sent| sent.result.is_failure()), "{operations:?} {id}");
    }
}

/// The client is told the first failure where it is told only one (clause 6.3.17), so what a
/// purge that was sent came to stands before those that were not.
#[tokio::test]
async fn what_a_sent_purge_came_to_stands_before_what_was_not_sent() {
    let vehicle = default_name("Vehicle");
    let block = |entity: Value, term: &str| json!({"entities": [entity], "propertyNames": [default_name(term)]});
    let warned = vehicles(&[]).insert_header("ngsild-warning", "199 broker-c \"no answer\"");
    let (source, mut registration) = registered_for_buses(&["purgeEntity", "queryEntity"], warned).await;
    let information = json!([
        block(json!({"type": vehicle, "idPattern": "urn:b:.*"}), "brand"),
        block(json!({"type": vehicle, "id": "urn:b:2"}), "speed"),
        block(json!({"type": default_name("Bus"), "id": "urn:v:1"}), "speed"),
    ]);
    registration.coverage.information = sonic_rs::from_value(&information).expect("valid information");
    let late = Mock::given(method("DELETE")).respond_with(ResponseTemplate::new(504)).with_priority(1);
    late.mount(&source.source).await;
    let results = purge_at(vec![registration], "type=Vehicle,Bus&idPattern=urn:.*&q=speed>5", "&drop=brand,speed").await;
    let answered: Vec<(u16, &str)> = results
        .iter()
        .flat_map(|sent| sent.reported_ids.iter().map(|id| (sent.result.status(), id.as_str())))
        .collect();
    let registration = "urn:ngsi-ld:ContextSourceRegistration:1";
    pretty_assertions::assert_eq!(answered, [(504, "urn:v:1"), (502, "urn:b:2"), (502, registration)]);
}

/// An entity the source left out may still have its brand, so it isn't purged with its owner
/// gone.
#[tokio::test]
async fn an_entity_a_source_left_out_is_not_reported_as_purged() {
    let vehicle = default_name("Vehicle");
    let warned = vehicles(&["urn:b:1"]).insert_header("ngsild-warning", "199 broker-c \"no answer\"");
    let (source, mut of_brand) = registered_for_buses(&["purgeEntity", "queryEntity"], warned).await;
    let information = json!([{"entities": [{"type": vehicle, "idPattern": "urn:b:.*"}], "propertyNames": [default_name("brand")]}]);
    of_brand.coverage.information = sonic_rs::from_value(&information).expect("valid information");
    let answer = json!({"success": ["urn:b:1", "urn:b:2", "urn:v:1"], "errors": []}).to_string();
    let owner = Mock::given(query_param("drop", "owner")).respond_with(ResponseTemplate::new(207).set_body_raw(answer, "application/json"));
    owner.with_priority(1).mount(&source.source).await;
    let beside = json!({
        "information": [{"entities": [{"type": vehicle}], "propertyNames": [default_name("owner")]}],
        "endpoint": endpoint(&source.source)
    });
    let (_, of_owner) = registered("urn:ngsi-ld:ContextSourceRegistration:2", &beside).await;
    let results = purge_at(vec![of_brand, of_owner], "type=Vehicle&idPattern=urn:.*", "&drop=brand,owner").await;
    pretty_assertions::assert_eq!(named_as_purged(&results), ["urn:b:1", "urn:v:1"]);
}

/// Entries of one type that differ by their patterns alone need one query, whose rows count
/// once against the limit of a request.
#[tokio::test]
async fn a_source_is_asked_once_for_the_entities_of_several_patterns() {
    let vehicle = default_name("Vehicle");
    let (source, mut registration) = registered_for_buses(&["purgeEntity", "queryEntity"], vehicles(&["urn:a:1", "urn:b:1", "urn:c:1"])).await;
    let information = json!([{"entities": [{"type": vehicle, "idPattern": "urn:a:.*"}, {"type": vehicle, "idPattern": "urn:b:.*"}]}]);
    registration.coverage.information = sonic_rs::from_value(&information).expect("valid information");
    purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
    let mut sent = asked(&source).await;
    sent.sort_unstable();
    pretty_assertions::assert_eq!(
        sent,
        [
            "DELETE id=urn:a:1&type=Vehicle",
            "DELETE id=urn:b:1&type=Vehicle",
            "GET type=Vehicle&idPattern=urn:.*&limit=1000",
        ]
    );
}

/// Clause 6.23.1: `queryBatch` is the same query under another binding, so a registration
/// that advertises it alone can be asked as well.
#[tokio::test]
async fn a_source_that_offers_the_batch_query_alone_is_asked_with_it() {
    let (source, registration) = registered_for_buses(&["purgeEntity", "queryBatch"], ResponseTemplate::new(500)).await;
    let page = |answer, priority| Mock::given(method("POST")).respond_with(answer).with_priority(priority);
    page(vehicles(&["urn:b:1", "urn:v:1"]), 1).up_to_n_times(1).mount(&source.source).await;
    page(vehicles(&[]), 2).mount(&source.source).await;
    purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
    let sent = asked(&source).await;
    pretty_assertions::assert_eq!(sent.last().map(String::as_str), Some("DELETE id=urn:b:1&type=Vehicle"), "{sent:?}");
}

/// Clauses 4.3.6.3 and 5.12: every entry is held to its own pattern and types, whether the
/// source has to be asked for its entities or not.
#[tokio::test]
async fn each_entry_is_purged_under_its_own_pattern_beside_the_others() {
    let (vehicle, bus) = (default_name("Vehicle"), default_name("Bus"));
    let held = &["urn:a:1", "urn:b:1", "urn:c:1"];
    for (information, expected) in [
        (
            json!([{"entities": [{"type": vehicle, "idPattern": "urn:a:.*"}, {"type": bus, "idPattern": "urn:b:.*"}]}]),
            vec!["DELETE id=urn:a:1&type=Vehicle", "DELETE id=urn:b:1&type=Bus"],
        ),
        (
            json!([{"entities": [{"type": vehicle, "idPattern": "urn:a:.*"}, {"type": bus}, {"type": vehicle, "id": "urn:c:1"}]}]),
            vec![
                "DELETE id=urn:a:1&type=Vehicle",
                "DELETE id=urn:c:1&type=Vehicle",
                "DELETE type=Bus&idPattern=urn:.*",
            ],
        ),
        (
            json!([{"entities": [{"type": vehicle, "idPattern": "urn:a:.*"}]}, {"entities": [{"type": vehicle, "idPattern": "urn:.:1"}]}]),
            vec!["DELETE id=urn:a:1&type=Vehicle", "DELETE id=urn:a:1,urn:b:1,urn:c:1&type=Vehicle"],
        ),
        (
            json!([{"entities": [{"type": vehicle, "idPattern": "urn:a:.*"}]}, {"entities": [{"type": vehicle, "idPattern": "urn:a:1"}]}]),
            vec!["DELETE id=urn:a:1&type=Vehicle"; 2],
        ),
    ] {
        let (source, mut registration) = registered_for_buses(&["purgeEntity", "queryEntity"], vehicles(held)).await;
        registration.coverage.information = sonic_rs::from_value(&information).expect("valid information");
        purge_at(vec![registration], "type=Vehicle,Bus&idPattern=urn:.*", "").await;
        let mut purges: Vec<String> = asked(&source).await.into_iter().filter(|request| request.starts_with("DELETE")).collect();
        purges.sort_unstable();
        pretty_assertions::assert_eq!(purges, expected, "{information}");
    }
}

/// The identifiers a source names can be more than one URL holds, as those a client names.
#[tokio::test]
async fn the_entities_a_source_names_are_spread_over_urls_that_fit() {
    let ids: Vec<String> = (100..400).map(|number| format!("urn:b:{}{number}", "x".repeat(40))).collect();
    let held: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (source, registration) = registered_for_buses(&["purgeEntity", "queryEntity"], vehicles(&held)).await;
    purge_at(vec![registration], "type=Vehicle&idPattern=urn:.*", "").await;
    let mut named = Vec::new();
    let mut purges = 0;
    for request in asked(&source).await {
        if let Some(list) = request.strip_prefix("DELETE id=").and_then(|rest| rest.strip_suffix("&type=Vehicle")) {
            purges += 1;
            named.extend(list.split(',').map(str::to_owned));
        }
    }
    named.sort_unstable();
    pretty_assertions::assert_eq!(named, ids);
    assert!(purges > 1, "{purges}");
}

/// A registration that repeats the client's pattern, has none, or registers an `id` it
/// matches leaves nothing to ask, so the source needs to offer no query.
#[tokio::test]
async fn a_purge_that_one_request_can_word_is_sent_at_once() {
    let vehicle = default_name("Vehicle");
    for (entry, expected) in [
        (json!({"type": vehicle, "idPattern": "urn:b:.*"}), "type=Vehicle&idPattern=urn:b:.*"),
        (json!({"type": vehicle}), "type=Vehicle&idPattern=urn:b:.*"),
        (json!({"type": vehicle, "id": "urn:b:1"}), "id=urn:b:1&type=Vehicle"),
    ] {
        let sent = purged(&json!([entry]), "type=Vehicle&idPattern=urn:b:.*", "").await;
        pretty_assertions::assert_eq!(sent, [expected], "{entry}");
    }
}

/// Clause 5.12 registers an entity by its type together with its `id` or `idPattern`, so
/// an identifier the client or the registration names is purged only as an entity of a type
/// it is registered for.
#[tokio::test]
async fn a_purge_names_an_identifier_only_with_the_types_it_is_registered_for() {
    let (bus, van) = (default_name("Bus"), default_name("Van"));
    let apart = json!([{"type": bus, "idPattern": "urn:b:.*"}, {"type": van, "idPattern": "urn:v:.*"}]);
    let alike = json!([{"type": bus, "idPattern": "urn:.*"}, {"type": van}]);
    let named = json!([{"type": bus, "id": "urn:x:1"}, {"type": van, "id": "urn:x:2"}, {"type": van, "id": "urn:x:3"}]);
    for (entities, query, expected) in [
        (&apart, "type=Bus&id=urn:b:1,urn:v:1", vec!["id=urn:b:1&type=Bus"]),
        (&apart, "type=Bus&id=urn:v:1", vec![]),
        (&apart, "type=Bus,Van&id=urn:b:1,urn:v:1", vec!["id=urn:b:1&type=Bus", "id=urn:v:1&type=Van"]),
        (
            &apart,
            "q=speed>5&id=urn:b:1,urn:v:1",
            vec!["id=urn:b:1&type=Bus&q=speed>5", "id=urn:v:1&type=Van&q=speed>5"],
        ),
        (&alike, "type=Bus,Van&id=urn:b:1,urn:v:1", vec!["id=urn:b:1,urn:v:1&type=Bus,Van"]),
        (&named, "type=Bus,Van", vec!["id=urn:x:1&type=Bus", "id=urn:x:2,urn:x:3&type=Van"]),
        (
            &named,
            "q=speed>5",
            vec!["id=urn:x:1&type=Bus&q=speed>5", "id=urn:x:2,urn:x:3&type=Van&q=speed>5"],
        ),
        (&named, "type=Bus,Van&idPattern=urn:x:[12]", vec!["id=urn:x:1&type=Bus", "id=urn:x:2&type=Van"]),
    ] {
        pretty_assertions::assert_eq!(purged(entities, query, "").await, expected, "{entities} {query}");
    }
}
