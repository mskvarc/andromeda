use crate::{
    port::history_reader::{RecordedAttributeShape, RecordedValueKind},
    stub_broker::{StubBroker, live_target, service},
    unrecorded_attributes::UnrecordedAttributes,
};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::json;

/// The request context, which names the three attributes.
fn context() -> ContextSpec {
    let terms = json!({"level": "https://example.com/level", "note": "https://example.com/note", "missing": "https://example.com/missing"});
    ContextSpec::from_body(JsonLiteral::admit(&terms.to_string()).expect("an admissible literal"))
}

fn named(name: &str) -> AttributeName {
    format!("https://example.com/{name}").parse().expect("a valid attribute name")
}

/// The aggregates a source answers of a Room with a `level`, for which the method
/// obtained no value.
fn level_of_a_room() -> TemporalHistory {
    let document = json!({"id": "urn:ngsi-ld:Room:1", "type": "Room", "level": {"type": "Property", "max": []}});
    let raw = RawJson::validated(document.to_string()).expect("raw JSON");
    TemporalHistory::Aggregates(AggregatedTemporalEntity::from_node(raw.piece()).expect("an aggregated entity"))
}

/// What nothing shows to have been recorded of `query`, whose sources answered a
/// `level` and whose store recorded a `note`.
async fn unrecorded(query: &str) -> Option<UnrecordedAttributes> {
    let params: TemporalQueryParameters = form::from_str(query).expect("a valid temporal query");
    let string = RecordedAttributeShape {
        family: AttributeType::Property,
        value_kind: RecordedValueKind::String,
    };
    service(StubBroker::new([]).recording(named("note"), [string]))
        .unrecorded_attributes(&live_target(), &params, &context(), &[level_of_a_room()])
        .await
        .expect("the names expand")
}

/// Clause 5.7.4.4 judges "the requested Attributes": the ones `attrs` or `pick`
/// names, for the methods that read a value.
#[tokio::test]
async fn an_attribute_neither_recorded_here_nor_answered_is_unrecorded() {
    for (query, unrecorded_for) in [
        (
            "attrs=level,note,missing&aggrMethods=max",
            Some((&["level", "note", "missing"][..], AggrMethod::Max)),
        ),
        (
            "pick=id,type,note,missing&aggrMethods=totalCount,avg,max",
            Some((&["note", "missing"], AggrMethod::Avg)),
        ),
        ("attrs=missing&aggrMethods=totalCount,distinctCount", None),
        ("attrs=level,note&aggrMethods=max", None),
        ("omit=missing&aggrMethods=max", None),
        ("aggrMethods=max", None),
    ] {
        let expected = unrecorded_for.map(|(requested, method)| UnrecordedAttributes {
            attributes: vec![named("missing")],
            requested: requested.iter().map(|name| named(name)).collect(),
            method,
        });
        assert_eq!(unrecorded(&format!("format=aggregatedValues&{query}")).await, expected, "{query}");
    }
    assert_eq!(unrecorded("attrs=missing").await, None);
}
