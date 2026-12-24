use crate::{
    error::TemporalError,
    gathered_fixture::{BRAND, SPEED, aggregates, context, instances},
    owed_names::ServedInstances,
    stub_broker::{StubBroker, service},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::owed_instances::OwedInstances;
use andromeda_ngsi_ld_request::error::ParameterError;
use pretty_assertions::assert_eq;
use std::slice;

/// The request context names one attribute by another term and knows nothing of the
/// other, whose name it leaves as it is.
#[tokio::test]
async fn a_list_is_named_as_the_context_names_its_attributes() {
    let service = service(StubBroker::new([]));
    let written: OwedInstances = "5 velocity|15 https://example.com/load @none".parse().expect("a list of owed instances");
    let expanded = service.expanded_owed(written.clone(), None, &context()).await.expect("the names expand");
    assert_eq!(expanded.to_string(), format!("5 {SPEED}|15 https://example.com/load @none"));
    assert_eq!(service.written_owed(expanded, &context()).await.expect("the names compact"), written);
}

/// No page of a retrieval owes an attribute its `attrs` leaves out, so a list that names
/// one isn't of a page of it.
#[tokio::test]
async fn a_list_that_names_another_attribute_than_the_retrieval_is_refused() {
    let service = service(StubBroker::new([]));
    for (attrs, fits) in [("velocity", true), (SPEED, true), ("brand", false)] {
        let owed: OwedInstances = "5 velocity".parse().expect("a list of owed instances");
        let attrs: AttributeName = attrs.parse().expect("a valid name");
        let expanded = service.expanded_owed(owed, Some(slice::from_ref(&attrs)), &context()).await;
        assert_eq!(expanded.is_ok(), fits, "{attrs}");
        assert!(
            expanded.is_ok() || matches!(expanded, Err(TemporalError::Request(ParameterError::PageLastNMisfit))),
            "{attrs}"
        );
    }
}

/// What a page that ends at noon of the first of January serves of `history`, by the
/// expanded name in order.
async fn served(history: &TemporalHistory, end: &str) -> Vec<(String, ServedInstances)> {
    let end = end.parse::<NgsiLdDateTime>().expect("a valid instant").get();
    let served = service(StubBroker::new([]))
        .served_instances(history, TimeProp::Observed, |instant| instant >= end, &context())
        .await
        .expect("the names expand");
    let mut served: Vec<(String, ServedInstances)> = served.into_iter().map(|(name, served)| (name.to_string(), served)).collect();
    served.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    served
}

/// An instance before the end of a page read backwards is past it. The Scope history
/// is on every page and counts for none.
#[tokio::test]
async fn the_instances_past_the_end_of_a_page_are_not_served() {
    for (end, counted) in [
        ("2023-12-31T12:00:00Z", ServedInstances { served: Some(1), past: false }),
        ("2024-01-01T12:00:00Z", ServedInstances { served: Some(0), past: true }),
    ] {
        assert_eq!(
            served(&instances().await, end).await,
            [(BRAND.to_owned(), counted), (SPEED.to_owned(), counted)],
            "{end}"
        );
    }
}

/// A period without a `totalCount` serves an unknown number of instances.
#[tokio::test]
async fn an_aggregate_serves_what_its_total_count_says() {
    let served = served(&aggregates(&["velocity"]), "2024-01-01T00:00:00Z").await;
    assert_eq!(served.len(), 1);
    assert_eq!(served[0].0, SPEED);
    assert!(!served[0].1.past);
}
