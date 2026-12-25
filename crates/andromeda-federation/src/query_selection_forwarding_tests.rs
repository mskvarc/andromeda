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
    provision_purge::ForwardPurgeRequest,
    request::{EntityMapInUse, TriggeringRequest},
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::context_source_alias::ContextSourceAlias;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::{filter::Filter, geo::geo_constraint::GeoConstraint, name_stage::Written};
use andromeda_ngsi_ld_request::query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters};
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};
use std::sync::Arc;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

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
struct Source {
    /// The registration identifier.
    id: &'static str,
    /// The mock the source answers from.
    source: MockServer,
}

/// A source answering every request with 204, registered as `id` with
/// `extra` merged into a registration of `Vehicle` entities serving every
/// operation the tests select by.
async fn registered(id: &'static str, extra: &Value) -> (Source, ContextSourceRegistration) {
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

fn service(store: Arc<FixedRegistrationStore>) -> FederationService {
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
            service
                .forward_purge(
                    &ContextTarget::Live,
                    ForwardPurgeRequest {
                        query: &params,
                        filters: &filters,
                        // The `purge_dataset_scope` extension removes the
                        // instances of the first `datasetId` the purge names.
                        dataset: params.dataset_id.as_deref().and_then(<[_]>::first),
                        local_ids: &[],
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
    let (source, registration) = registered("urn:ngsi-ld:ContextSourceRegistration:1", &json!({"information": [{"entities": entities}]})).await;
    let service = service(Arc::new(FixedRegistrationStore::new(vec![registration])));
    let context = ContextSpec::none();
    let params: EntityQueryParameters = serde_urlencoded::from_str(query).expect("a valid entity query");
    let filters = expanded(&service, &context, None, None).await;
    let request = ForwardPurgeRequest {
        query: &params,
        filters: &filters,
        dataset: None,
        local_ids: &[],
        query_string: &format!("{query}{acting}"),
        entity_map: EntityMapInUse::None,
        context: &context,
        triggering: TriggeringRequest::default(),
    };
    let results = service.forward_purge(&ContextTarget::Live, request).await.expect("the purge is forwarded");
    let requests = received(&source.source).await;
    pretty_assertions::assert_eq!(results.len(), requests.len(), "one result for each purge");
    let decoded = |request: &wiremock::Request| {
        let pairs = request.url.query_pairs().map(|(name, value)| format!("{name}={value}"));
        pairs.collect::<Vec<_>>().join("&")
    };
    let mut sent: Vec<String> = requests.iter().map(decoded).collect();
    sent.sort_unstable();
    sent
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
            vec!["type=Vehicle&q=speed>5&drop=speed"],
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
