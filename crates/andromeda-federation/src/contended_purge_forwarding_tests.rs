//! Several purges at one source that delete what the client's filters read (clause 5.6.21.4):
//! each entity loses all of it by one request, or nothing.

use crate::{
    fixed_registration_store::FixedRegistrationStore,
    mock_source::{endpoint, received},
    query_selection_forwarding_tests::{
        Source,
        asked,
        default_name,
        entities,
        purge_at,
        purge_through,
        purge_under,
        purges_asked,
        registered,
        service,
        vehicles,
    },
    request::EntityMapInUse,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{entity_map::EntityMap, registration::ContextSourceRegistration};
use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
use sonic_rs::{JsonValueMutTrait, Value, json};
use std::{sync::Arc, time::Duration};
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{header, method, query_param, query_param_is_missing},
};

/// A selection by the speed and the size.
const QUERY: &str = "type=Vehicle&q=speed>5;size>3";
/// Both go.
const ACTING: &str = "&drop=speed,size";
/// What a registration offers for its source to be asked.
const QUERIED: [&str; 2] = ["purgeEntity", "queryEntity"];

/// The information of the attributes `terms` of `entities`.
fn block(entities: &Value, terms: &[&str]) -> Value {
    let names: Vec<String> = terms.iter().map(|term| default_name(term)).collect();
    json!({"entities": entities, "propertyNames": names})
}

/// Every entity of `entity_type`.
fn all(entity_type: &str) -> Value {
    json!([{"type": default_name(entity_type)}])
}

/// The Vehicle `id`.
fn vehicle(id: &str) -> Value {
    json!([{"type": default_name("Vehicle"), "id": id}])
}

/// A registration of the attributes `terms` of `entities` that offers a query.
fn queried(entities: &Value, terms: &[&str]) -> Value {
    json!({"information": [block(entities, terms)], "operations": QUERIED})
}

/// `registration` with the member `name` too.
fn with(mut registration: Value, name: &str, value: Value) -> Value {
    if let Some(members) = registration.as_object_mut() {
        members.insert(name, value);
    }
    registration
}

/// Registrations `urn:r:1` and so on of one source, one for each of `members`.
async fn registrations_of_one_source(members: Vec<Value>) -> (Source, Vec<ContextSourceRegistration>) {
    let mut members = members.into_iter();
    let first = members.next().expect("a registration");
    let (source, first) = registered("urn:r:1", &first).await;
    let mut registrations = vec![first];
    for (id, members) in ["urn:r:2", "urn:r:3"].into_iter().zip(members) {
        let beside = with(members, "endpoint", json!(endpoint(&source.source)));
        registrations.push(registered(id, &beside).await.1);
    }
    (source, registrations)
}

/// Have `source` answer the query for `urn:v:1` alone with `named`, and any other with
/// `every`.
async fn answer(source: &Source, named: ResponseTemplate, every: ResponseTemplate) {
    let named = Mock::given(method("GET")).and(query_param("id", "urn:v:1")).respond_with(named);
    named.with_priority(1).mount(&source.source).await;
    let every = Mock::given(method("GET")).and(query_param_is_missing("id")).respond_with(every);
    every.with_priority(1).mount(&source.source).await;
}

/// The status and the reported identifiers of each result, by its registration, sorted.
async fn reported(registrations: Vec<ContextSourceRegistration>, query: &str, acting: &str) -> Vec<String> {
    let results = purge_at(registrations, query, acting).await;
    let mut reported: Vec<String> = results
        .iter()
        .map(|sent| {
            let ids: Vec<&str> = sent.reported_ids.iter().map(Identifier::as_str).collect();
            format!("{} {} {}", sent.result.registration_id, sent.result.status(), ids.join(","))
        })
        .collect();
    reported.sort_unstable();
    reported
}

/// Two registrations of the same entities are carried out by one request, which needs no
/// query. Whatever it comes to is reported for both, and after a failure the same request
/// deletes all of it.
#[tokio::test]
async fn registrations_of_the_same_entities_are_purged_by_one_request() {
    let members = || {
        vec![
            json!({"information": [block(&all("Vehicle"), &["speed"])]}),
            json!({"information": [block(&all("Vehicle"), &["size"])]}),
        ]
    };
    let (source, registrations) = registrations_of_one_source(members()).await;
    let failed = Mock::given(method("DELETE")).respond_with(ResponseTemplate::new(503));
    failed.up_to_n_times(1).with_priority(1).mount(&source.source).await;
    pretty_assertions::assert_eq!(
        reported(registrations.clone(), QUERY, ACTING).await,
        ["urn:r:1 503 urn:r:1", "urn:r:2 503 urn:r:2"]
    );
    pretty_assertions::assert_eq!(reported(registrations, QUERY, ACTING).await, ["urn:r:1 204 urn:r:1", "urn:r:2 204 urn:r:2"]);
    let purge = "DELETE type=Vehicle&drop=speed,size&q=speed>5;size>3";
    pretty_assertions::assert_eq!(asked(&source).await, [purge, purge]);
}

/// Where one names an entity the other names beside many, the source tells which there are,
/// and each is named once, with all that goes of it. The filters stay in the purge.
#[tokio::test]
async fn an_entity_two_purges_name_is_purged_by_one_of_both() {
    let apart = vec![queried(&vehicle("urn:v:1"), &["speed"]), queried(&all("Vehicle"), &["size"])];
    let reversed = apart.iter().rev().cloned().collect();
    let blocks = json!({"information": [block(&vehicle("urn:v:1"), &["speed"]), block(&all("Vehicle"), &["size"])], "operations": QUERIED});
    for members in [apart, reversed, vec![blocks]] {
        let (source, registrations) = registrations_of_one_source(members).await;
        answer(&source, vehicles(&["urn:v:1"]), vehicles(&["urn:v:1", "urn:v:2", "urn:v:3"])).await;
        let results = purge_at(registrations, QUERY, ACTING).await;
        assert!(results.iter().all(|sent| !sent.is_incomplete()));
        let sent = asked(&source).await;
        let (queries, purges) = sent.split_at(2);
        let mut queries = queries.to_vec();
        queries.sort_unstable();
        pretty_assertions::assert_eq!(
            queries,
            [
                "GET id=urn:v:1&type=Vehicle&q=speed>5;size>3&limit=1000",
                "GET type=Vehicle&q=speed>5;size>3&limit=1000"
            ]
        );
        let mut purges: Vec<String> = purges.iter().map(|purge| purge.replace("size,speed", "speed,size")).collect();
        purges.sort_unstable();
        pretty_assertions::assert_eq!(
            purges,
            [
                "DELETE id=urn:v:1&type=Vehicle&drop=speed,size&q=speed>5;size>3",
                "DELETE id=urn:v:2,urn:v:3&type=Vehicle&drop=size&q=speed>5;size>3",
            ]
        );
    }
}

/// An entity goes by every purge that names its types, also where only one of the queries
/// found it: the source warned, or the entity changed in between. One of other types doesn't.
#[tokio::test]
async fn an_entity_only_one_query_found_is_purged_of_all_the_same() {
    let warned = |answer: ResponseTemplate| answer.insert_header("ngsild-warning", "199 broker-c \"no answer\"");
    let both = "DELETE id=urn:v:1&type=Vehicle&drop=speed,size&q=speed>5;size>3";
    let speed = "DELETE id=urn:v:1&type=Vehicle&drop=speed&q=speed>5;size>3";
    for (others, types, buses, purge, is_reported) in [
        ("Vehicle", &["Vehicle"][..], vehicles(&[]), both, false),
        ("Vehicle", &["Vehicle"], warned(vehicles(&[])), both, true),
        ("Bus", &["Vehicle"], vehicles(&[]), speed, false),
        ("Bus", &["Vehicle", "Bus"], vehicles(&[]), both, false),
    ] {
        let members = vec![queried(&vehicle("urn:v:1"), &["speed"]), queried(&all(others), &["size"])];
        let (source, registrations) = registrations_of_one_source(members).await;
        answer(&source, entities(&[("urn:v:1", types)]), buses).await;
        let results = purge_at(registrations, "type=Vehicle,Bus&q=speed>5;size>3", ACTING).await;
        pretty_assertions::assert_eq!(purges_asked(&source).await, [purge], "{others} {types:?}");
        let failed: Vec<&str> = results
            .iter()
            .filter(|sent| sent.result.is_failure())
            .map(|sent| sent.result.registration_id.as_str())
            .collect();
        pretty_assertions::assert_eq!(failed, if is_reported { vec!["urn:r:2"] } else { vec![] }, "{others} {types:?}");
    }
}

/// Header fields that tell the source who asks.
fn credentials(value: &str) -> Value {
    json!([{"key": "authorization", "value": value}, {"key": "x-fleet", "value": "north"}])
}

/// What no filter reads goes for each registration by itself, and only the rest has to go by
/// one request. Where each deletes the same of the rest, even that goes by two.
#[tokio::test]
async fn only_what_the_filters_read_has_to_go_by_one_request() {
    let of = |name: &str, first: Value, second: Value, terms: &[&str]| {
        let registration = |terms: &[&str], value: Value| with(json!({"information": [block(&all("Vehicle"), terms)]}), name, value);
        vec![registration(terms, first), registration(&["speed"], second)]
    };
    let datasets = "&datasetId=urn:d:1,urn:d:2";
    for (members, asked_for, expected) in [
        (
            of("datasetId", json!(["urn:d:1"]), json!(["urn:d:2"]), &["speed", "brand"]),
            datasets,
            vec![
                "DELETE type=Vehicle&drop=brand&q=speed>5&datasetId=urn:d:1",
                "DELETE type=Vehicle&drop=speed&q=speed>5&datasetId=urn:d:1,urn:d:2",
            ],
        ),
        (
            of("contextSourceInfo", credentials("one"), credentials("two"), &["speed", "brand"]),
            "",
            vec![
                "DELETE type=Vehicle&drop=brand&q=speed>5",
                "DELETE type=Vehicle&drop=speed&q=speed>5",
                "DELETE type=Vehicle&drop=speed&q=speed>5",
            ],
        ),
        (
            of(
                "contextSourceInfo",
                credentials("one"),
                json!([{"key": "x-fleet", "value": "north"}, {"key": "authorization", "value": "one"}]),
                &["speed", "brand"],
            ),
            "",
            vec!["DELETE type=Vehicle&drop=speed,brand&q=speed>5"],
        ),
        // The source passes the second one on, whatever the first deletes of its own.
        (
            of("management", json!({"localOnly": true}), json!({}), &["speed"]),
            "",
            vec![
                "DELETE type=Vehicle&drop=speed&q=speed>5",
                "DELETE type=Vehicle&drop=speed&q=speed>5&local=true",
            ],
        ),
    ] {
        let (source, registrations) = registrations_of_one_source(members).await;
        let results = purge_at(registrations, &format!("type=Vehicle&q=speed>5{asked_for}"), "&drop=speed,brand").await;
        assert!(results.iter().all(|sent| !sent.is_incomplete()), "{expected:?}");
        let mut sent = asked(&source).await;
        sent.sort_unstable();
        pretty_assertions::assert_eq!(sent, expected);
    }
}

/// `attrs` finds an entity by any of the names, so one that lost the speed is still found by
/// its size, and nothing has to go together. A `q` that reads one of them changes that.
#[tokio::test]
async fn names_the_filters_only_look_for_hide_nothing_from_each_other() {
    let of = |entity_type: &str, term: &str| json!({"information": [block(&all(entity_type), &[term])]});
    let members = || vec![of("Vehicle", "speed"), of("Bus", "size")];
    let (source, registrations) = registrations_of_one_source(members()).await;
    let results = purge_at(registrations, "type=Vehicle,Bus&attrs=speed,size", ACTING).await;
    assert!(results.iter().all(|sent| !sent.is_incomplete()));
    let expected = ["DELETE type=Bus&drop=size&attrs=speed,size", "DELETE type=Vehicle&drop=speed&attrs=speed,size"];
    pretty_assertions::assert_eq!(purges_asked(&source).await, expected);

    let (source, registrations) = registrations_of_one_source(members()).await;
    let results = purge_at(registrations, "type=Vehicle,Bus&attrs=speed,size&q=speed>5", ACTING).await;
    pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [422, 422]);
    pretty_assertions::assert_eq!(asked(&source).await, Vec::<String>::new());
}

/// Tables 5.2.9-2 and 5.2.34-1: one request for several registrations is an attempt of each.
/// It waits as long as the most patient of them, and isn't made while one of them cools down.
#[tokio::test]
async fn a_request_for_several_registrations_is_an_attempt_of_each() {
    let of = |term: &str, management: Value| json!({"information": [block(&all("Vehicle"), &[term])], "management": management});
    let members = vec![of("speed", json!({"timeout": 50})), of("size", json!({"timeout": 20_000, "cooldown": 60_000}))];
    let (source, registrations) = registrations_of_one_source(members).await;
    let late = ResponseTemplate::new(503).set_delay(Duration::from_millis(200));
    Mock::given(method("DELETE")).respond_with(late).with_priority(1).mount(&source.source).await;
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    let service = service(Arc::clone(&store));
    for (round, status) in [503, 504].into_iter().enumerate() {
        let results = purge_through(&service, QUERY, ACTING, EntityMapInUse::None).await;
        pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [status, status], "{round}");
        pretty_assertions::assert_eq!(asked(&source).await.len(), 1, "{round}");
        pretty_assertions::assert_eq!(store.recorded_outcomes(), 2, "{round}");
    }
}

/// A registration that names no entities covers every one the client asks for, so it is
/// purged together with one that names their type.
#[tokio::test]
async fn a_registration_without_entities_is_purged_with_one_of_the_type() {
    let any = json!({"information": [{"propertyNames": [default_name("speed")]}]});
    let of_vehicles = json!({"information": [block(&all("Vehicle"), &["size"])]});
    for (query, named) in [(QUERY.to_owned(), ""), (format!("{QUERY}&id=urn:v:1"), "id=urn:v:1&")] {
        let (source, registrations) = registrations_of_one_source(vec![any.clone(), of_vehicles.clone()]).await;
        let results = purge_at(registrations, &query, ACTING).await;
        assert!(results.iter().all(|sent| !sent.is_incomplete()), "{query}");
        let purge = format!("DELETE {named}type=Vehicle&drop=speed,size&q=speed>5;size>3");
        pretty_assertions::assert_eq!(asked(&source).await, [purge], "{query}");
    }
}

/// Purges that were made one are asked about for every registration they are for: each has to
/// offer the query, whichever comes first, and each is recorded.
#[tokio::test]
async fn a_query_for_a_purge_of_several_registrations_is_a_query_of_each() {
    let of = |term: &str, value: &str| with(queried(&all("Vehicle"), &[term]), "contextSourceInfo", credentials(value));
    let (query, acting) = ("type=Vehicle&q=speed>5;size>3;brand==1", "&drop=speed,size,brand");
    let members = [of("speed", "one"), of("size", "one"), of("brand", "two")];
    let (source, registrations) = registrations_of_one_source(members.to_vec()).await;
    let none = Mock::given(method("GET")).respond_with(vehicles(&[]));
    none.with_priority(1).mount(&source.source).await;
    let store = Arc::new(FixedRegistrationStore::new(registrations));
    purge_through(&service(Arc::clone(&store)), query, acting, EntityMapInUse::None).await;
    pretty_assertions::assert_eq!(asked(&source).await.len(), 2);
    pretty_assertions::assert_eq!(store.recorded_outcomes(), 3);

    let [speed, size, brand] = members;
    let unqueried = with(size, "operations", json!(["purgeEntity"]));
    for members in [vec![speed.clone(), unqueried.clone(), brand.clone()], vec![unqueried, speed, brand]] {
        let (source, registrations) = registrations_of_one_source(members).await;
        let results = purge_at(registrations, query, acting).await;
        pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [422, 422, 422]);
        pretty_assertions::assert_eq!(asked(&source).await, Vec::<String>::new());
    }
}

/// A query two registrations share is asked while one of them may be, so a registration that
/// cools down keeps nothing from the other.
#[tokio::test]
async fn a_shared_query_is_asked_for_a_registration_that_does_not_cool_down() {
    let of = |pattern: &str, management: Value| {
        let entities = json!([{"type": default_name("Vehicle"), "idPattern": pattern}]);
        json!({"information": [{"entities": entities}], "operations": QUERIED, "management": management})
    };
    let cooling = of("urn:v:a.*", json!({"cooldown": 60_000}));
    let other = of("urn:v:b.*", json!({}));
    for members in [vec![cooling.clone(), other.clone()], vec![other, cooling]] {
        let (source, registrations) = registrations_of_one_source(members).await;
        answer(&source, vehicles(&[]), vehicles(&["urn:v:a1", "urn:v:b1"])).await;
        let failed = Mock::given(query_param("id", "urn:v:a1")).respond_with(ResponseTemplate::new(503));
        failed.with_priority(1).mount(&source.source).await;
        let store = Arc::new(FixedRegistrationStore::new(registrations));
        let service = service(Arc::clone(&store));
        for (status, attempts) in [(503, 4), (504, 6)] {
            let results = purge_through(&service, "type=Vehicle&idPattern=urn:v:.*", "", EntityMapInUse::None).await;
            let mut statuses: Vec<u16> = results.iter().map(|sent| sent.result.status()).collect();
            statuses.sort_unstable();
            pretty_assertions::assert_eq!(statuses, [204, status]);
            pretty_assertions::assert_eq!(store.recorded_outcomes(), attempts, "{status}");
        }
    }
}

/// The same holds where the source has to be asked, as for two patterns.
#[tokio::test]
async fn an_entity_two_patterns_name_is_purged_of_the_same_under_both() {
    let of = |pattern: &str, value: &str| {
        let entities = json!([{"type": default_name("Vehicle"), "idPattern": pattern}]);
        with(queried(&entities, &["speed"]), "contextSourceInfo", credentials(value))
    };
    let (source, registrations) = registrations_of_one_source(vec![of("urn:v:1.*", "one"), of("urn:v:.*1$", "two")]).await;
    answer(&source, vehicles(&[]), vehicles(&["urn:v:11", "urn:v:12", "urn:v:21"])).await;
    let results = purge_at(registrations, "type=Vehicle&idPattern=urn:v:.*&q=speed>5", "&drop=speed").await;
    assert!(results.iter().all(|sent| !sent.is_incomplete()));
    let purge = |ids: &str| format!("DELETE id={ids}&type=Vehicle&drop=speed&q=speed>5");
    pretty_assertions::assert_eq!(purges_asked(&source).await, [purge("urn:v:11,urn:v:12"), purge("urn:v:11,urn:v:21")]);
}

/// Registrations that ask their source the same thing share its answer, and no query counts
/// against the limit of another one.
#[tokio::test]
async fn a_source_is_asked_once_for_registrations_it_answers_alike() {
    let of = |pattern: &str, info: Value| {
        let entities = json!([{"type": default_name("Vehicle"), "idPattern": pattern}]);
        with(queried(&entities, &["speed"]), "contextSourceInfo", info)
    };
    let in_a_context = json!([
        {"key": "authorization", "value": "one"},
        {"key": "x-fleet", "value": "north"},
        {"key": "jsonldContext", "value": NGSI_LD_CORE_CONTEXT_URL.as_str()}
    ]);
    for (second, queries) in [(credentials("one"), 1), (credentials("two"), 2), (in_a_context, 2)] {
        let members = vec![of("urn:v:a.*", credentials("one")), of("urn:v:b.*", second.clone())];
        let (source, registrations) = registrations_of_one_source(members).await;
        let ids = |kind: &str| (0..6_000).map(|number| format!("urn:v:{kind}{number}")).collect::<Vec<_>>();
        for (value, kind) in [("one", "a"), ("two", "b")] {
            let ids = ids(kind);
            let held: Vec<&str> = ids.iter().map(String::as_str).collect();
            let get = Mock::given(method("GET")).and(header("authorization", value)).respond_with(vehicles(&held));
            get.with_priority(1).mount(&source.source).await;
        }
        let results = purge_at(registrations, "type=Vehicle&idPattern=urn:v:.*&q=speed>5", "&drop=speed").await;
        assert!(results.iter().all(|sent| !sent.is_incomplete()), "{second}");
        let sent = asked(&source).await;
        pretty_assertions::assert_eq!(sent.iter().filter(|request| request.starts_with("GET")).count(), queries, "{second}");
    }
}

/// Entities that every purge names by their identifiers, and of the same types, are known
/// without the source, so it needs to offer no query.
#[tokio::test]
async fn purges_that_name_every_entity_need_no_query() {
    let two = json!([{"type": default_name("Vehicle"), "id": "urn:v:1"}, {"type": default_name("Vehicle"), "id": "urn:v:2"}]);
    let members = vec![
        json!({"information": [block(&vehicle("urn:v:1"), &["speed"])]}),
        json!({"information": [block(&two, &["size"])]}),
    ];
    let (source, registrations) = registrations_of_one_source(members).await;
    let results = purge_at(registrations, QUERY, ACTING).await;
    assert!(results.iter().all(|sent| !sent.is_incomplete()));
    let mut sent = asked(&source).await;
    sent.sort_unstable();
    pretty_assertions::assert_eq!(
        sent,
        [
            "DELETE id=urn:v:1&type=Vehicle&drop=speed,size&q=speed>5;size>3",
            "DELETE id=urn:v:2&type=Vehicle&drop=size&q=speed>5;size>3",
        ]
    );

    // The source alone knows whether the vehicle is a bus too.
    let bus = json!([{"type": default_name("Bus"), "id": "urn:v:1"}]);
    let members = vec![
        json!({"information": [block(&vehicle("urn:v:1"), &["speed"])]}),
        json!({"information": [block(&bus, &["size"])]}),
    ];
    let (source, registrations) = registrations_of_one_source(members).await;
    let results = purge_at(registrations, "type=Vehicle,Bus&q=speed>5;size>3", ACTING).await;
    pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [422, 422]);
    pretty_assertions::assert_eq!(asked(&source).await, Vec::<String>::new());
}

/// An entity a query under other credentials doesn't find isn't there for them, and neither is
/// one behind a source that is asked for what it holds itself alone.
#[tokio::test]
async fn an_entity_a_source_holds_for_one_registration_alone_is_purged_under_it() {
    let local = with(queried(&all("Vehicle"), &["speed"]), "management", json!({"localOnly": true}));
    let (source, registrations) = registrations_of_one_source(vec![local, queried(&all("Vehicle"), &["size"])]).await;
    let own = Mock::given(method("GET")).and(query_param("local", "true")).respond_with(vehicles(&[]));
    own.with_priority(1).mount(&source.source).await;
    let every = Mock::given(method("GET")).respond_with(vehicles(&["urn:v:1"]));
    every.with_priority(2).mount(&source.source).await;
    let results = purge_at(registrations, QUERY, ACTING).await;
    assert!(results.iter().all(|sent| !sent.is_incomplete()));
    let purge = "DELETE id=urn:v:1&type=Vehicle&drop=size&q=speed>5;size>3";
    pretty_assertions::assert_eq!(purges_asked(&source).await, [purge]);
}

/// A source that answers with an entity of none of the types it was asked for says nothing
/// reliable of any, so nothing is deleted. One whose types can't be read goes by what named
/// it, unless the source may have left it out of the answer for another purge.
#[tokio::test]
async fn an_answer_that_contradicts_its_query_is_not_acted_on() {
    let unreadable = || {
        let entities = json!([{"id": "urn:v:1", "type": "Vehicle", "speed": {"type": "Property"}}]);
        ResponseTemplate::new(200).set_body_raw(entities.to_string(), "application/json")
    };
    let warned = |answer: ResponseTemplate| answer.insert_header("ngsild-warning", "199 broker-c \"no answer\"");
    let speed = "DELETE id=urn:v:1&type=Vehicle&drop=speed&q=speed>5;size>3";
    for (named, every, purges, statuses) in [
        (entities(&[("urn:v:1", &["Tram"])]), vehicles(&["urn:v:2"]), vec![], vec![502, 502]),
        (unreadable(), vehicles(&[]), vec![speed], vec![204]),
        (unreadable(), warned(vehicles(&[])), vec![], vec![502, 502]),
    ] {
        let members = vec![queried(&vehicle("urn:v:1"), &["speed"]), queried(&all("Vehicle"), &["size"])];
        let (source, registrations) = registrations_of_one_source(members).await;
        answer(&source, named, every).await;
        let results = purge_at(registrations, QUERY, ACTING).await;
        pretty_assertions::assert_eq!(purges_asked(&source).await, purges, "{statuses:?}");
        pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), statuses);
    }
}

/// A posted query needs a type, and the wildcard asks for what the source holds itself, so a
/// registration that names no type and offers that query alone can't be asked.
#[tokio::test]
async fn a_posted_query_is_not_sent_without_a_type() {
    let any = json!({"information": [{"propertyNames": [default_name("speed")]}], "operations": ["purgeEntity", "queryBatch"]});
    let (source, registrations) = registrations_of_one_source(vec![any, queried(&all("Vehicle"), &["size"])]).await;
    let results = purge_at(registrations, "q=speed>5;size>3", ACTING).await;
    pretty_assertions::assert_eq!(results.iter().map(|sent| sent.result.status()).collect::<Vec<_>>(), [422, 422]);
    pretty_assertions::assert_eq!(asked(&source).await, Vec::<String>::new());
}

/// Everything but what the client keeps goes with what another registration lists of it, each
/// name read under the context of its own registration.
#[tokio::test]
async fn what_the_client_keeps_stays_where_another_registration_lists_what_goes() {
    let context = json!([{"key": "jsonldContext", "value": NGSI_LD_CORE_CONTEXT_URL.as_str()}]);
    let whole = json!({"information": [{"entities": all("Vehicle")}], "operations": QUERIED});
    let (listed, elsewhere) = (queried(&all("Vehicle"), &["speed"]), with(whole.clone(), "contextSourceInfo", context));
    let owner = default_name("owner");
    for (members, expected) in [
        (vec![listed.clone(), whole], "type=Vehicle&keep=owner".to_owned()),
        (vec![listed, elsewhere], format!("type=Vehicle&keep={owner}")),
    ] {
        let (source, registrations) = registrations_of_one_source(members).await;
        purge_at(registrations, QUERY, "&keep=owner").await;
        pretty_assertions::assert_eq!(purges_asked(&source).await, [format!("DELETE {expected}&q=speed>5;size>3")]);
    }
}

/// A source that can't tell the entities is sent no purge at all under the registrations that
/// take part, and each of them is reported.
#[tokio::test]
async fn nothing_is_deleted_where_a_source_cannot_tell_the_entities() {
    let unqueried = json!({"information": [block(&all("Vehicle"), &["size"]), block(&all("Vehicle"), &["brand"])]});
    let (source, registrations) = registrations_of_one_source(vec![queried(&vehicle("urn:v:1"), &["speed"]), unqueried]).await;
    pretty_assertions::assert_eq!(
        reported(registrations, QUERY, "&drop=speed,size,brand").await,
        ["urn:r:1 422 urn:v:1", "urn:r:2 422 urn:r:2"]
    );
    pretty_assertions::assert_eq!(asked(&source).await, Vec::<String>::new());

    // The third registration shares a purge of the bus with the second one, and is refused that alone.
    let bus = json!([{"type": default_name("Bus"), "id": "urn:b:1"}]);
    let second = json!({"information": [block(&json!([{"type": default_name("Vehicle"), "idPattern": "urn:v:.*"}]), &["size"]), block(&bus, &["speed"])], "operations": QUERIED});
    let third = json!({"information": [block(&bus, &["size"]), block(&all("Bus"), &["owner"])], "operations": QUERIED});
    let members = vec![queried(&vehicle("urn:v:1"), &["speed"]), second, third];
    let (source, registrations) = registrations_of_one_source(members).await;
    answer(&source, vehicles(&["urn:v:1"]), ResponseTemplate::new(503)).await;
    pretty_assertions::assert_eq!(
        reported(registrations, "type=Vehicle,Bus&q=speed>5;size>3", "&drop=speed,size,owner").await,
        ["urn:r:1 503 urn:v:1", "urn:r:2 503 urn:b:1", "urn:r:3 204 urn:r:3", "urn:r:3 503 urn:b:1"]
    );
    pretty_assertions::assert_eq!(purges_asked(&source).await, ["DELETE type=Bus&drop=owner&q=speed>5;size>3"]);
}

/// A request has one list of `datasetId`s for all its attributes, and one set of header
/// fields. So an entity two registrations give up different attributes of, each in datasets
/// or with credentials of its own, keeps all of it and is reported. The others go.
#[tokio::test]
async fn an_entity_no_one_request_can_purge_keeps_everything() {
    let dataset = |id: &str| json!([id]);
    let credentials = |value: &str| json!([{"key": "authorization", "value": value}]);
    let datasets = "&datasetId=urn:d:1,urn:d:2";
    for (name, first, second, asked_for, rest) in [
        ("datasetId", dataset("urn:d:1"), dataset("urn:d:2"), datasets, "&datasetId=urn:d:2"),
        ("contextSourceInfo", credentials("one"), credentials("two"), "", ""),
        ("management", json!({"localOnly": true}), json!({}), "", ""),
    ] {
        let members = vec![
            with(queried(&vehicle("urn:v:1"), &["speed"]), name, first),
            with(queried(&all("Vehicle"), &["size"]), name, second),
        ];
        let (source, registrations) = registrations_of_one_source(members).await;
        answer(&source, vehicles(&["urn:v:1"]), vehicles(&["urn:v:1", "urn:v:2"])).await;
        pretty_assertions::assert_eq!(
            reported(registrations, &format!("{QUERY}{asked_for}"), ACTING).await,
            ["urn:r:1 422 urn:v:1", "urn:r:2 204 urn:v:2", "urn:r:2 422 urn:v:1"],
            "{name}"
        );
        let purge = format!("DELETE id=urn:v:2&type=Vehicle&drop=size&q=speed>5;size>3{rest}");
        pretty_assertions::assert_eq!(purges_asked(&source).await, [purge], "{name}");
    }
}

/// The instances of one attribute in different datasets go together, since the list names
/// nothing more of it than the registrations do.
#[tokio::test]
async fn the_datasets_of_one_attribute_are_purged_by_one_request() {
    let of = |dataset: &str| with(json!({"information": [block(&all("Vehicle"), &["speed"])]}), "datasetId", json!([dataset]));
    let (source, registrations) = registrations_of_one_source(vec![of("urn:d:1"), of("urn:d:2")]).await;
    let results = purge_at(registrations, "type=Vehicle&q=speed>5&datasetId=urn:d:1,urn:d:2", "&drop=speed").await;
    pretty_assertions::assert_eq!(results.len(), 2);
    pretty_assertions::assert_eq!(asked(&source).await, ["DELETE type=Vehicle&drop=speed&q=speed>5&datasetId=urn:d:1,urn:d:2"]);

    // The speed left in one dataset may not match any more, so these aren't sent apart either.
    let of = |entities: &Value, dataset: &str| with(queried(entities, &["speed"]), "datasetId", json!([dataset]));
    let members = vec![of(&vehicle("urn:v:1"), "urn:d:1"), of(&all("Vehicle"), "urn:d:2")];
    let (source, registrations) = registrations_of_one_source(members).await;
    answer(&source, vehicles(&["urn:v:1"]), vehicles(&["urn:v:1", "urn:v:2"])).await;
    purge_at(registrations, "type=Vehicle&q=speed>5&datasetId=urn:d:1,urn:d:2", "&drop=speed").await;
    pretty_assertions::assert_eq!(
        purges_asked(&source).await,
        [
            "DELETE id=urn:v:1&type=Vehicle&drop=speed&q=speed>5&datasetId=urn:d:1,urn:d:2",
            "DELETE id=urn:v:2&type=Vehicle&drop=speed&q=speed>5&datasetId=urn:d:2",
        ]
    );
}

/// The registration a purge is sent under spells its names. An attribute another one brings
/// in from a context of its own is named by its IRI, so no term is read as another attribute.
#[tokio::test]
async fn an_attribute_of_another_context_is_named_in_full() {
    let context = json!([{"key": "jsonldContext", "value": NGSI_LD_CORE_CONTEXT_URL.as_str()}]);
    let members = vec![
        queried(&all("Vehicle"), &["speed"]),
        with(queried(&all("Vehicle"), &["size"]), "contextSourceInfo", context),
    ];
    let (source, registrations) = registrations_of_one_source(members).await;
    purge_at(registrations, QUERY, ACTING).await;
    let size = default_name("size");
    let purge = format!("DELETE type=Vehicle&drop=speed,{size}&q=speed>5;size>3");
    pretty_assertions::assert_eq!(asked(&source).await, [purge]);

    // It keeps that name where the purge is taken apart, here for a registration with credentials.
    let context = json!([{"key": "jsonldContext", "value": NGSI_LD_CORE_CONTEXT_URL.as_str()}]);
    let members = vec![
        queried(&all("Vehicle"), &["speed", "brand"]),
        with(queried(&all("Vehicle"), &["size"]), "contextSourceInfo", context),
        with(queried(&all("Vehicle"), &["speed", "size"]), "contextSourceInfo", credentials("one")),
    ];
    let (source, registrations) = registrations_of_one_source(members).await;
    purge_at(registrations, QUERY, "&drop=speed,size,brand").await;
    let purge = |dropped: &str| format!("DELETE type=Vehicle&drop={dropped}&q=speed>5;size>3");
    pretty_assertions::assert_eq!(
        purges_asked(&source).await,
        [purge("brand"), purge(&format!("speed,{size}")), purge("speed,size")]
    );
}

/// A purge that settles two registrations waits as any other of the last turn does: the brand
/// that is left could no longer be found with the speed and the size gone.
#[tokio::test]
async fn a_purge_for_several_registrations_waits_for_the_others_of_its_source() {
    let of = |term: &str| json!({"information": [block(&all("Vehicle"), &[term])]});
    let (source, registrations) = registrations_of_one_source(vec![of("speed"), of("size"), of("brand")]).await;
    let brand = Mock::given(query_param("drop", "brand")).respond_with(ResponseTemplate::new(503));
    brand.up_to_n_times(1).with_priority(1).mount(&source.source).await;
    let acting = "&drop=speed,size,brand";
    pretty_assertions::assert_eq!(
        reported(registrations.clone(), QUERY, acting).await,
        ["urn:r:1 503 urn:r:1", "urn:r:2 503 urn:r:2", "urn:r:3 503 urn:r:3"]
    );
    let brand = "DELETE type=Vehicle&drop=brand&q=speed>5;size>3";
    pretty_assertions::assert_eq!(asked(&source).await, [brand]);
    purge_at(registrations, QUERY, acting).await;
    let all = "DELETE type=Vehicle&drop=speed,size&q=speed>5;size>3";
    pretty_assertions::assert_eq!(asked(&source).await, [brand, brand, all]);
}

/// Three registrations contend together where each shares an entity with the next.
#[tokio::test]
async fn every_registration_that_shares_an_entity_is_settled_with_the_others() {
    let two = |first: &str, second: &str| {
        let entities = [first, second].map(|id| json!({"type": default_name("Vehicle"), "id": id}));
        json!(entities.to_vec())
    };
    let members = vec![
        queried(&vehicle("urn:v:1"), &["speed"]),
        queried(&two("urn:v:1", "urn:v:2"), &["size"]),
        queried(&two("urn:v:2", "urn:v:3"), &["speed"]),
    ];
    let (source, registrations) = registrations_of_one_source(members).await;
    purge_at(registrations, QUERY, ACTING).await;
    pretty_assertions::assert_eq!(
        purges_asked(&source).await,
        [
            "DELETE id=urn:v:1&type=Vehicle&drop=speed,size&q=speed>5;size>3",
            "DELETE id=urn:v:2&type=Vehicle&drop=size,speed&q=speed>5;size>3",
            "DELETE id=urn:v:3&type=Vehicle&drop=speed&q=speed>5;size>3",
        ]
    );
}

/// Clause 5.5.14: a purge for one registration names the map its source is linked to. One
/// for registrations with different maps there names none, since neither is known to hold
/// every entity of the other.
#[tokio::test]
async fn a_purge_names_the_map_its_registrations_share() {
    for (second, expected) in [("urn:m:1", Some("urn:m:1")), ("urn:m:2", None)] {
        let of = |term: &str| json!({"information": [block(&all("Vehicle"), &[term])]});
        let (source, registrations) = registrations_of_one_source(vec![of("speed"), of("size")]).await;
        let map: EntityMap = sonic_rs::from_value(&json!({
            "id": "urn:m:own",
            "type": "EntityMap",
            "expiresAt": "2099-01-01T00:00:00Z",
            "entityMap": {"urn:v:1": ["urn:r:1", "urn:r:2"]},
            "linkedMaps": {"urn:r:1": "urn:m:1", "urn:r:2": second}
        }))
        .expect("a valid map");
        let query = format!("{QUERY}&id=urn:v:1");
        purge_under(registrations, &query, ACTING, EntityMapInUse::Referenced(&map)).await;
        let sent = received(&source.source).await;
        let named: Vec<Option<&str>> = sent
            .iter()
            .map(|request| request.headers.get("ngsild-entitymap").and_then(|value| value.to_str().ok()))
            .collect();
        pretty_assertions::assert_eq!(named, [expected], "{second}");
    }
}
