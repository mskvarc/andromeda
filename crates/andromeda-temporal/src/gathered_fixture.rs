//! The histories a read gathered, for the tests of what reduces them.

use crate::{answered_fixture::answered, stub_broker::uri};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::{
        StreamExtent,
        aggregated_entity::AggregatedTemporalEntity,
        aggregation_row::TemporalAggregationRow,
        period_bounds::PeriodBounds,
        temporal_history::TemporalHistory,
    },
};
use sonic_rs::json;

/// The attribute the request context names `velocity`.
pub(crate) const SPEED: &str = "https://example.com/speed";
/// The attribute the request context names `brand`.
pub(crate) const BRAND: &str = "https://example.com/brand";
/// The reified Scope.
pub(crate) const SCOPE: &str = "https://uri.etsi.org/ngsi-ld/scope";

/// The request context, which names `speed` by the term `velocity`.
pub(crate) fn context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&json!({"velocity": SPEED, "brand": BRAND}).to_string()).expect("an admissible literal"))
}

/// One entity holding `speed`, `brand` and a Scope, as a source answers it.
pub(crate) async fn instances() -> TemporalHistory {
    TemporalHistory::Instances(
        answered(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": "2024-01-01T00:00:00Z"}],
            "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}],
            "brand": [{"type": "Property", "value": "Mercedes", "observedAt": "2024-01-01T00:00:00Z"}]
        }))
        .await,
    )
}

/// The aggregates of `names`, as the request context names them.
pub(crate) fn aggregates(names: &[&str]) -> TemporalHistory {
    let rows: Vec<TemporalAggregationRow> = names
        .iter()
        .map(|name| TemporalAggregationRow {
            attribute_name: name.parse().expect("an attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            period: PeriodBounds {
                start: "2024-01-01T00:00:00Z".parse().expect("a valid instant"),
                end: "2024-01-02T00:00:00Z".parse().expect("a valid instant"),
            },
            avg: None,
            min: None,
            max: None,
            sum: None,
            sumsq: None,
            stddev: None,
            total_count: Some(1),
            distinct_count: None,
            group_keys: Vec::new(),
            stream_extent: StreamExtent::Whole,
        })
        .collect();
    TemporalHistory::Aggregates(AggregatedTemporalEntity::from_rows(
        uri("urn:ngsi-ld:Vehicle:1"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        &rows,
        &[AggrMethod::TotalCount],
        0,
        AttributeName::clone,
    ))
}

/// The attributes each of `histories` holds, in order.
pub(crate) fn held_names(histories: &[TemporalHistory]) -> Vec<Vec<String>> {
    histories
        .iter()
        .map(|history| {
            let mut names: Vec<String> = match history {
                TemporalHistory::Instances(document) => document.entity().attributes().keys().map(ToString::to_string).collect(),
                TemporalHistory::Aggregates(entity) => entity.attrs.keys().map(ToString::to_string).collect(),
            };
            names.sort_unstable();
            names
        })
        .collect()
}
