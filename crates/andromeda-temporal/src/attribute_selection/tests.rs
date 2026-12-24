use crate::{
    gathered_fixture::{BRAND, SCOPE, SPEED, aggregates, context, held_names, instances},
    stub_broker::{StubBroker, service, uri},
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pretty_assertions::assert_eq;
use std::{collections::HashSet, slice};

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

/// Clause 4.21 names the Scope by its keyword in `pick` and `omit`, and clause
/// C.5.16 as the Property it is in `attrs`.
#[tokio::test]
async fn a_read_keeps_the_scope_unless_a_list_leaves_it_out() {
    for (lists, standing) in [
        ("timerel=after", ScopeStanding::Kept),
        ("attrs=velocity", ScopeStanding::LeftOut),
        ("attrs=velocity,scope", ScopeStanding::Kept),
        ("pick=id,velocity", ScopeStanding::LeftOut),
        ("pick=scope,velocity", ScopeStanding::Kept),
        ("omit=velocity", ScopeStanding::Kept),
        ("omit=scope", ScopeStanding::LeftOut),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(lists).expect("a valid temporal query");
        let read = service(StubBroker::new([])).scope_standing(&params, &context()).await;
        assert_eq!(read.expect("every name expands"), standing, "{lists}");
    }
}

/// A Scope query reads the Scope whatever the lists and the representation leave of
/// it, and no aggregate has one.
#[tokio::test]
async fn a_gathered_read_has_a_use_for_the_scope_it_answers_or_filters_by() {
    for (query, standing) in [
        ("q=velocity>5", ScopeStanding::Kept),
        ("q=velocity>5&omit=scope", ScopeStanding::LeftOut),
        ("q=velocity>5&format=aggregatedValues&aggrMethods=max", ScopeStanding::LeftOut),
        ("q=velocity>5&format=groupedValues&aggrMethods=max&aggrGroupBy=scope", ScopeStanding::LeftOut),
        ("scopeQ=/a&attrs=velocity&pick=id", ScopeStanding::Kept),
        ("scopeQ=/a&format=aggregatedValues&aggrMethods=max", ScopeStanding::Kept),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
        let read = service(StubBroker::new([])).gathered_scope(&params, &context()).await;
        assert_eq!(read.expect("every name expands"), standing, "{query}");
    }
}

/// Clause 5.7.4.4 step S1 asks one part of an entity for an instance of a named
/// attribute, whatever the `datasetId`s step S8 keeps afterwards.
#[tokio::test]
async fn a_part_holding_a_named_attribute_selects_its_entity() {
    let params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=velocity&datasetId=urn:ngsi-ld:Dataset:a").expect("a valid temporal query");
    let vehicle = HashSet::from([uri("urn:ngsi-ld:Vehicle:1")]);
    for (part, expected) in [
        (instances().await, vehicle.clone()),
        (aggregates(&["velocity"]), vehicle),
        (aggregates(&["brand"]), HashSet::new()),
    ] {
        let selected = service(StubBroker::new([]))
            .selected_by_a_part([&part], &params, &context())
            .await
            .expect("every name expands");
        assert_eq!(selected, expected, "{:?}", held_names(slice::from_ref(&part)));
    }
}

/// Clause 5.7.4.4 step S1 asks for data "corresponding to the temporal query
/// interval", so an instance outside it that a source answers all the same
/// selects nothing, and an attribute the cut of a page leaves empty does.
#[tokio::test]
async fn a_part_selects_its_entity_by_an_instance_in_the_window_alone() {
    let mut cut = instances().await;
    cut.retain_instants(TimeProp::Observed, |_| false);
    let held = instances().await;
    for (part, window, selects) in [
        (&held, "timerel=after&timeAt=2020-01-01T00:00:00Z", true),
        (&held, "timerel=before&timeAt=2020-01-01T00:00:00Z", false),
        (&cut, "timerel=after&timeAt=2020-01-01T00:00:00Z", true),
    ] {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(&format!("attrs=velocity&{window}")).expect("a valid temporal query");
        let selected = service(StubBroker::new([]))
            .selected_by_a_part([part], &params, &context())
            .await
            .expect("every name expands");
        assert_eq!(!selected.is_empty(), selects, "{window}");
    }
}

#[tokio::test]
async fn a_query_without_the_list_reduces_nothing() {
    assert_eq!(
        selected(both().await, "pick=velocity").await,
        [vec![BRAND, SPEED, SCOPE], vec!["brand", "velocity"]]
    );
}
