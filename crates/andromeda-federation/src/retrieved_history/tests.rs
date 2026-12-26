use crate::{
    fixed_registration_store::{FixedRegistrationStore, offline_service_over},
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    instance_budget::InstanceBudget,
    mock_source::{answer_in_turn, endpoint, received},
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest, TriggeringRequest},
    source_reach::SourceReach,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use http::StatusCode;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::{num::NonZeroU32, sync::Arc};
use wiremock::{MockServer, ResponseTemplate};

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

const HISTORY_PATH: &str = "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1";

/// The page of a history with the speed of `day`, stopping there when `stops` says so,
/// and pointing at the query `next` when given.
fn page(day: u32, stops: bool, next: Option<&str>) -> ResponseTemplate {
    let body = json!({
        "id": VEHICLE,
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": day, "observedAt": format!("2020-01-0{day}T00:00:00Z")}]
    });
    let status = if stops { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mut page = ResponseTemplate::new(status).set_body_raw(sonic_rs::to_vec(&body).expect("the page serializes"), "application/json");
    if stops {
        page = page.insert_header("Content-Range", format!("DateTime 2019-01-01T00:00:00Z-2020-01-0{day}T00:00:00Z/*"));
    }
    if let Some(next) = next {
        page = page.insert_header("Link", format!("<{HISTORY_PATH}?{next}>; rel=\"next\""));
    }
    page
}

/// How many instances the retrieval of the vehicle's history from a source answering
/// `pages` gathers with a budget of `maximum`, and the query of every request for them.
async fn gathered(pages: [ResponseTemplate; 3], maximum: u32) -> (usize, Vec<String>) {
    let source = MockServer::start().await;
    answer_in_turn(&source, "GET", HISTORY_PATH, pages).await;
    let registration: ContextSourceRegistration = sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:a",
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(&source),
        "operations": ["retrieveTemporal"],
        "information": [{"entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration");
    let service = offline_service_over(Arc::new(FixedRegistrationStore::new(vec![registration])));
    let id: Identifier = VEHICLE.parse().expect("a valid identifier");
    let params: TemporalQueryParameters = form::from_str("timerel=after&timeAt=2019-01-01T00:00:00Z").expect("a valid temporal query");
    let request = ForwardRetrieveRequest {
        entity_id: &id,
        reach: SourceReach::Every,
        client_query: ClientQuery::TemporalRetrieve {
            id: &id,
            params: &params,
            traversal: TemporalTraversal::WalkedHere,
        },
        context: &ContextSpec::none(),
        triggering: TriggeringRequest::default(),
        mode_filter: CsrModeFilter::All,
        entity_map: EntityMapInUse::None,
    };
    let instances = InstanceBudget::new(NonZeroU32::new(maximum).expect("a positive limit"));
    let outcome = service
        .forward_temporal_retrieve_history(&ContextTarget::Live, request, &instances)
        .await
        .expect("the history is within its budget");
    let [answer] = outcome.results.as_slice() else {
        panic!("one source answers");
    };
    assert_eq!((&answer.warnings, &answer.partial_pages), (&Vec::new(), &Vec::new()));
    let held = answer.entities.iter().map(TemporalHistory::instance_count).sum();
    let requests = received(&source).await;
    let queries = requests.iter().map(|request| request.url.query().unwrap_or_default().to_owned());
    (held, queries.collect())
}

/// Clause 6.3.10: each page of a history is asked for once, and charged once. A page
/// that says where it stopped is read on by the window, whatever its pointer names;
/// one that does not is read on by its pointer.
#[tokio::test]
async fn a_retrieved_history_is_asked_for_once() {
    let from = |day: &str| format!("options=sysAttrs&timerel=after&timeAt={day}T00%3A00%3A00Z");
    let first = String::from("timerel=after&timeAt=2019-01-01T00%3A00%3A00Z&options=sysAttrs");
    let by_window = [first.clone(), from("2020-01-01"), from("2020-01-02")];
    for (stops, pointers, expected) in [
        (
            true,
            [
                Some("timerel=after&timeAt=2020-01-01T00:00:00.000001Z"),
                Some("timerel=after&timeAt=2020-01-02T00:00:00.000001Z"),
            ],
            by_window.clone(),
        ),
        (true, [Some("cursor=2"), Some("cursor=3")], by_window.clone()),
        (true, [None, None], by_window),
        (
            false,
            [Some("cursor=2"), Some("cursor=3")],
            [first, String::from("cursor=2"), String::from("cursor=3")],
        ),
    ] {
        let [second, third] = pointers;
        let pages = [page(1, stops, second), page(2, stops, third), page(3, false, None)];
        assert_eq!(gathered(pages, 3).await, (3, expected.to_vec()), "{pointers:?}, stopping {stops}");
    }
}
