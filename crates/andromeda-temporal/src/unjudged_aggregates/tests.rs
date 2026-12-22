use crate::stub_broker::{StubBroker, service, uri};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

const EIGHT: &str = "2026-11-06T08:00:00Z";
const NINE: &str = "2026-11-06T09:00:00Z";
const TEN: &str = "2026-11-06T10:00:00Z";

/// The request context, which names one attribute both `label` and `name`.
fn context() -> ContextSpec {
    let terms = json!({"label": "https://example.com/name", "name": "https://example.com/name", "level": "https://example.com/level"});
    ContextSpec::from_body(JsonLiteral::admit(&terms.to_string()).expect("an admissible literal"))
}

/// The aggregates a source answers of the Room `number`, a `name` it aggregated
/// as `name` beside a `level` with a value for every period.
fn room(number: u32, name: &Value) -> TemporalHistory {
    let document = json!({
        "id": format!("urn:ngsi-ld:Room:{number}"),
        "type": "Room",
        "level": {"type": "Property", "avg": [[3, EIGHT, NINE]]},
        "name": name,
    });
    let raw = RawJson::validated(document.to_string()).expect("raw JSON");
    TemporalHistory::Aggregates(AggregatedTemporalEntity::from_node(raw.piece()).expect("an aggregated entity"))
}

async fn unjudged(query: &str, answered: &[TemporalHistory]) -> Vec<Identifier> {
    let params: TemporalQueryParameters = serde_urlencoded::from_str(&format!("format=aggregatedValues&{query}")).expect("a valid temporal query");
    service(StubBroker::new([]))
        .unjudged_aggregates(answered, &params, &context())
        .await
        .expect("the names expand")
}

/// Clause 5.7.4.4 judges "the requested Attributes": an aggregate without a
/// value leaves one unjudged only where `attrs` or `pick` names it, by any of
/// its terms, and the counting methods are defined for every data type.
#[tokio::test]
async fn an_aggregate_without_a_value_leaves_a_named_attribute_unjudged() {
    let answered = [room(1, &json!({"type": "Property", "avg": [], "distinctCount": [[1, EIGHT, NINE]]}))];
    for (query, found) in [
        ("aggrMethods=avg&attrs=name", true),
        ("aggrMethods=avg&pick=id,type,label", true),
        ("aggrMethods=distinctCount,avg&pick=name,level", true),
        ("aggrMethods=avg&attrs=level", false),
        ("aggrMethods=avg&pick=id,type", false),
        ("aggrMethods=avg&omit=level", false),
        ("aggrMethods=avg", false),
        ("aggrMethods=distinctCount&attrs=name", false),
    ] {
        let expected = if found { vec![uri("urn:ngsi-ld:Room:1")] } else { Vec::new() };
        assert_eq!(unjudged(query, &answered).await, expected, "{query}");
    }
}

/// A period only `totalCount` answers held instances the average is not
/// defined for, whatever another period averages to.
#[tokio::test]
async fn a_period_counted_and_not_averaged_leaves_its_entity_unjudged() {
    let average = json!([[5, NINE, TEN]]);
    let answered = [
        room(1, &json!({"type": "Property", "avg": average, "totalCount": [[1, NINE, TEN]]})),
        room(
            2,
            &json!({"type": "Property", "avg": average, "totalCount": [[1, EIGHT, NINE], [1, NINE, TEN]]}),
        ),
        room(
            3,
            &json!([
                {"type": "Property", "avg": average, "totalCount": [[1, NINE, TEN]]},
                {"type": "Property", "datasetId": "urn:ngsi-ld:Dataset:x", "avg": [], "totalCount": [[1, NINE, TEN]]},
            ]),
        ),
    ];
    assert_eq!(
        unjudged("aggrMethods=avg&pick=id,name", &answered).await,
        vec![uri("urn:ngsi-ld:Room:2"), uri("urn:ngsi-ld:Room:3")]
    );
}
