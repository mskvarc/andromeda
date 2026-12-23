use crate::{
    error::TemporalError,
    read::tests::{after_2020, minute, observed, paging_service},
    stub_broker::{admitted, live_target, uri},
    temporal_not_found_reason::TemporalNotFoundReason,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
use andromeda_ngsi_ld_query::temporal::source_answers::SourceAnswers;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::Duration;

/// The Scope `/a`, set `days` after 01:00 on the first of 2020.
fn set(days: i64) -> TemporalHistoryRow {
    let instant = minute(0) + Duration::days(days);
    TemporalHistoryRow {
        attribute_name: properties::SCOPE.as_str().parse().expect("the scope IRI"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        value: TemporalValue::Scopes(vec!["/a".parse().expect("a scope path")]),
        observed_at: Some(instant),
        recorded_at: instant,
        created_at: Some(instant),
        modified_at: Some(instant),
        instance: EvolutionInstance::Scope,
        metadata: None,
        stream_extent: StreamExtent::Whole,
    }
}

/// Clause 5.7.3.4 leaves out an Entity whose time series "does not include data
/// corresponding to the temporal query interval". The page of a window holds the
/// Scope in force when it opens, which was set before it. A Scope set inside it is
/// data of it, and without a window there is no interval to have none in.
#[tokio::test]
async fn a_scope_set_before_the_window_is_no_data_in_it() {
    let every = admitted(TemporalQueryParameters::default());
    let speed = || observed("speed", [1], StreamExtent::Whole);
    for (rows, params, answered) in [
        (vec![set(-2)], after_2020(None), false),
        (vec![set(-2), set(1)], after_2020(None), true),
        ([vec![set(-2)], speed()].concat(), after_2020(None), true),
        (vec![set(-2)], every, true),
    ] {
        let held = rows.len();
        let read = paging_service(rows)
            .get(
                &live_target(),
                &uri("urn:ngsi-ld:Vehicle:1"),
                &params,
                &ContextSpec::core_only(),
                SourceAnswers::Absent,
            )
            .await;
        match read {
            Ok(result) => {
                assert!(answered);
                let document = result.history.instances().expect("a history of instances");
                pretty_assertions::assert_eq!(document.instance_count(), held);
            }
            Err(TemporalError::NotFound(TemporalNotFoundReason::NoInstanceSelected { .. })) => assert!(!answered),
            Err(error) => panic!("the history reads: {error:?}"),
        }
    }
}
