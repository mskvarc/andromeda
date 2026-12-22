use crate::{
    gathered_fixture::{BRAND, SCOPE, SPEED, aggregates, context, held_names, instances},
    stub_broker::{StubBroker, service, uri},
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pretty_assertions::assert_eq;
use std::collections::HashSet;

/// The attributes each of `histories` holds once selected by `query`, those
/// not selected left out.
async fn selected(histories: Vec<TemporalHistory>, query: &str) -> Vec<Vec<String>> {
    selected_beside(histories, query, &HashSet::new()).await
}

/// [`selected`], the store having selected the entities `here` names.
async fn selected_beside(mut histories: Vec<TemporalHistory>, query: &str, here: &HashSet<Identifier>) -> Vec<Vec<String>> {
    let params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
    service(StubBroker::new([]))
        .select_by_attributes(&mut histories, &params, &context(), here)
        .await
        .expect("every name expands");
    held_names(&histories)
}

async fn both() -> Vec<TemporalHistory> {
    vec![instances().await, aggregates(&["velocity", "brand"])]
}

/// Clause 5.7.4.3: the names are "also used as query projection attributes",
/// whatever the representation.
#[tokio::test]
async fn instances_and_aggregates_keep_the_named_attributes_alone() {
    assert_eq!(selected(both().await, "attrs=velocity").await, [[SPEED], ["velocity"]]);
}

/// Clause 5.7.4.3: at least one of the names "shall exist in order for an
/// Entity to be selected".
#[tokio::test]
async fn an_evolution_holding_no_named_attribute_is_not_selected() {
    let speeding = aggregates(&["velocity"]);
    assert_eq!(selected(vec![aggregates(&["brand"]), speeding], "attrs=velocity,colour").await, [["velocity"]]);
    assert_eq!(selected(vec![instances().await], "attrs=colour").await, Vec::<Vec<String>>::new());
}

/// Clause 6.3.10: a page cut before the first instance of a named attribute
/// names the attribute without an instance, or an aggregated one of this
/// broker's not at all, and the entity is still the one the list selected.
#[tokio::test]
async fn an_evolution_cut_before_its_named_attribute_stays_selected() {
    let mut cut = instances().await;
    cut.retain_instants(TimeProp::Observed, |_| false);
    assert_eq!(selected(vec![cut], "attrs=velocity").await, [[SPEED]]);
    let here = HashSet::from([uri("urn:ngsi-ld:Vehicle:1")]);
    assert_eq!(selected_beside(vec![aggregates(&[])], "attrs=velocity", &here).await, [Vec::<String>::new()]);
}

/// Clause 4.18 makes the Scope a Property in the temporal representation, and
/// annex C clause C.5.16 names it in `attrs` beside the attribute that selects
/// the Entity.
#[tokio::test]
async fn the_reified_scope_stays_only_when_the_list_names_it() {
    assert_eq!(selected(vec![instances().await], "attrs=velocity,scope").await, [[SPEED, SCOPE]]);
    assert_eq!(selected(vec![instances().await], "attrs=scope").await, Vec::<Vec<String>>::new());
}

/// Clause 5.7.4.4 step S8 removes attributes, never the Entity, and a source
/// asked for one dataset does not say what it holds in another.
#[tokio::test]
async fn under_a_dataset_an_evolution_holding_no_named_attribute_stays_without_attributes() {
    assert_eq!(
        selected(both().await, "attrs=colour&datasetId=urn:ngsi-ld:Dataset:a").await,
        [Vec::<String>::new(), Vec::new()]
    );
}

#[tokio::test]
async fn a_query_without_the_list_reduces_nothing() {
    assert_eq!(
        selected(both().await, "pick=velocity").await,
        [vec![BRAND, SPEED, SCOPE], vec!["brand", "velocity"]]
    );
}
