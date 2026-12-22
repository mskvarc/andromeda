use crate::{
    answered_fixture::answered,
    history_projection::HistoryProjection,
    stub_broker::{StubBroker, service, uri},
};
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
use andromeda_ngsi_ld_query::projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm};
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;
use sonic_rs::json;

const SPEED: &str = "https://example.com/speed";
const BRAND: &str = "https://example.com/brand";
const SCOPE: &str = "https://uri.etsi.org/ngsi-ld/scope";

/// The request context, which names `speed` by the term `velocity`.
fn context() -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&json!({"velocity": SPEED, "brand": BRAND}).to_string()).expect("an admissible literal"))
}

fn attribute(iri: &str) -> ExpandedProjectionTerm {
    linking(iri, Vec::new())
}

fn linking(iri: &str, linked: Vec<ExpandedProjectionTerm>) -> ExpandedProjectionTerm {
    ExpandedProjectionTerm::Attribute {
        iri: IriBuf::new(iri.to_owned()).expect("valid IRI"),
        linked,
    }
}

fn pick(terms: Vec<ExpandedProjectionTerm>) -> ExpandedProjection {
    ExpandedProjection::builder().pick(terms).build()
}

fn omit(terms: Vec<ExpandedProjectionTerm>) -> ExpandedProjection {
    ExpandedProjection::builder().omit(terms).build()
}

/// One entity holding `speed`, `brand` and a Scope, as a source answers it.
async fn instances() -> TemporalHistory {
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
fn aggregates(names: &[&str]) -> TemporalHistory {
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

/// The attributes each of `histories` holds once reduced, those left no
/// member left out.
async fn reduced(mut histories: Vec<TemporalHistory>, projection: &ExpandedProjection) -> Vec<Vec<String>> {
    service(StubBroker::new([]))
        .project_histories(&mut histories, projection, &context())
        .await
        .expect("every name expands");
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

/// Clause 5.7.4.5 reduces every Entity of the payload whatever its
/// representation: the instances by their expanded names, the aggregates by the
/// terms the request context gives them.
#[tokio::test]
async fn instances_and_aggregates_are_reduced_alike() {
    let both = || async { vec![instances().await, aggregates(&["velocity", "brand"])] };
    assert_eq!(
        reduced(both().await, &pick(vec![ExpandedProjectionTerm::Id, attribute(SPEED)])).await,
        [[SPEED], ["velocity"]]
    );
    assert_eq!(
        reduced(both().await, &omit(vec![ExpandedProjectionTerm::Scope, attribute(SPEED)])).await,
        [[BRAND], ["brand"]]
    );
    let beside = ExpandedProjection::builder()
        .pick(vec![attribute(SPEED), attribute(BRAND)])
        .omit(vec![attribute(BRAND)])
        .build();
    assert_eq!(reduced(both().await, &beside).await, [[SPEED], ["velocity"]]);
}

/// Clause 4.21: `R{N}` names `N` inside the Entity `R` links to, so a `pick`
/// of it keeps `R` and an `omit` of it does not take `R` away.
#[tokio::test]
async fn a_linked_entity_term_keeps_its_relationship() {
    let nested = || linking(SPEED, vec![attribute(BRAND)]);
    assert_eq!(reduced(vec![instances().await], &pick(vec![nested()])).await, [[SPEED]]);
    assert_eq!(reduced(vec![instances().await], &omit(vec![nested()])).await, [[BRAND, SPEED, SCOPE]]);
}

/// Clause 4.18 reifies the Scope in a Temporal Evolution, yet clause 4.21
/// names it by the keyword `scope`.
#[tokio::test]
async fn the_reified_scope_goes_by_its_keyword() {
    assert_eq!(reduced(vec![instances().await], &pick(vec![ExpandedProjectionTerm::Scope])).await, [[SCOPE]]);
    assert_eq!(
        reduced(vec![instances().await], &omit(vec![ExpandedProjectionTerm::Scope])).await,
        [[BRAND, SPEED]]
    );
}

#[tokio::test]
async fn an_empty_projection_reduces_nothing() {
    assert_eq!(
        reduced(vec![aggregates(&["velocity", "brand"])], &ExpandedProjection::default()).await,
        [["brand", "velocity"]]
    );
}

/// Clause 5.7.3.4: an evolution reduced to no member is none at all, while one
/// that keeps its `id` or `type` still answers.
#[tokio::test]
async fn an_evolution_left_no_member_is_left_out() {
    let speed_alone = || vec![aggregates(&["velocity"])];
    assert_eq!(reduced(speed_alone(), &pick(vec![attribute(BRAND)])).await, Vec::<Vec<String>>::new());
    assert_eq!(
        reduced(
            speed_alone(),
            &omit(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type, attribute(SPEED)])
        )
        .await,
        Vec::<Vec<String>>::new()
    );
    assert_eq!(
        reduced(speed_alone(), &pick(vec![ExpandedProjectionTerm::Type, attribute(BRAND)])).await,
        [Vec::<String>::new()]
    );
}

/// Clause 4.5.19.0 gives an aggregated representation no Scope, so keeping
/// `scope` alone leaves it no member.
#[test]
fn a_pick_of_the_scope_leaves_an_aggregated_evolution_no_member() {
    let picking = pick(vec![ExpandedProjectionTerm::Scope]);
    assert!(!HistoryProjection::of(&picking).leaves_members(&aggregates(&[])));
}
