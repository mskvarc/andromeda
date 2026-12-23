use crate::{
    gathered_fixture::{BRAND, SCOPE, SPEED, aggregates, context, held_names, instances},
    history_projection::HistoryProjection,
    stub_broker::{StubBroker, service},
};
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm};
use indexmap::IndexMap;
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;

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

/// The attributes each of `histories` holds once reduced, those left no
/// member left out.
async fn reduced(mut histories: Vec<TemporalHistory>, projection: &ExpandedProjection) -> Vec<Vec<String>> {
    service(StubBroker::new([]))
        .project_histories(&mut histories, projection, &context())
        .await
        .expect("every name expands");
    held_names(&histories)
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

/// Clause 6.3.10: an attribute whose instances all lie past the cut of a source's
/// page is a member of the evolution all the same.
#[tokio::test]
async fn an_attribute_past_the_cut_keeps_its_evolution() {
    let past_the_cut = || {
        let emptied = IndexMap::from([(SPEED.parse().expect("a valid attribute name"), None)]);
        TemporalHistory::Instances(TemporalDocument::new(EntityDocument::default(), EntitySystemTimes::default(), emptied))
    };
    for (picked, evolutions) in [(SPEED, 1), (BRAND, 0)] {
        assert_eq!(
            reduced(vec![past_the_cut()], &pick(vec![attribute(picked)])).await.len(),
            evolutions,
            "{picked}"
        );
    }
}

/// Clause 4.5.19.0 gives an aggregated representation no Scope, so keeping
/// `scope` alone leaves it no member.
#[test]
fn a_pick_of_the_scope_leaves_an_aggregated_evolution_no_member() {
    let picking = pick(vec![ExpandedProjectionTerm::Scope]);
    assert!(!HistoryProjection::of(&picking).leaves_members(&aggregates(&[])));
}
