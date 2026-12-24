use crate::{
    error::TemporalError,
    held_part::HeldPart,
    query_reading::QueryReading,
    read::tests::{after_2020, minute, observed, paging_service, recording_reader::RecordingReader},
    stub_broker::{StubBroker, admitted, live_target, service_reading, uri},
    temporal_not_found_reason::TemporalNotFoundReason,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_type::AttributeType, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    TemporalValue,
    evolution_instance::EvolutionInstance,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    page_window::PageWindow,
    projection::written_projection_term::WrittenProjectionTerm,
    temporal::{contributed_entities::ContributedEntities, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::{
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
    representation_parameter::WrittenValue,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::Duration;
use pretty_assertions::assert_eq;
use std::sync::Arc;

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

/// The removal of the Scope `days` after 01:00 on the first of 2020, which its
/// `deletedAt` alone dates.
fn removed(days: i64) -> TemporalHistoryRow {
    let deleted_at = minute(0) + Duration::days(days);
    TemporalHistoryRow {
        value: TemporalValue::Tombstone { deleted_at },
        observed_at: None,
        ..set(days)
    }
}

/// `params` keeping the members `pick` names and leaving out those `omit` names.
fn projecting(params: &TemporalQueryParameters, pick: &[&str], omit: &[&str]) -> AdmittedTemporalRequest {
    let terms = |names: &[&str]| -> Vec<WrittenProjectionTerm> {
        let term = |name: &&str| WrittenProjectionTerm {
            name: name.parse().expect("a valid name"),
            linked: Vec::new(),
        };
        names.iter().map(term).collect()
    };
    admitted(TemporalQueryParameters {
        pick: Some(terms(pick)).filter(|terms| !terms.is_empty()),
        omit: Some(terms(omit)).filter(|terms| !terms.is_empty()),
        ..params.clone()
    })
}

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
            .get(&live_target(), &uri(VEHICLE), &params, &ContextSpec::core_only(), SourceAnswers::Absent)
            .await;
        match read {
            Ok(result) => {
                assert!(answered);
                let document = result.history.instances().expect("a history of instances");
                assert_eq!(document.instance_count(), held);
            }
            Err(TemporalError::NotFound(TemporalNotFoundReason::NoInstanceSelected { .. })) => assert!(!answered),
            Err(error) => panic!("the history reads: {error:?}"),
        }
    }
}

/// Clause 5.7.3.5 reduces an Entity once it is found, so the Scope is answered on its
/// own where the window holds data the projection leaves out, and a query lists the
/// Entities it has selected by such data.
#[tokio::test]
async fn a_read_that_keeps_the_scope_alone_answers_the_one_in_force() {
    let after = TemporalQueryParameters::clone(&after_2020(None));
    let speed = "https://example.com/speed";
    for (pick, omit) in [(vec!["scope"], vec![]), (vec![], vec!["id", "type", speed])] {
        let params = projecting(&after, &pick, &omit);
        let rows = || [vec![set(-2)], observed("speed", [1], StreamExtent::Whole)].concat();
        let broker = StubBroker::new([]).paging(uri(VEHICLE), rows()).listing([uri(VEHICLE)]);
        let service = service_reading(Arc::new(RecordingReader::over(broker)));
        let context = ContextSpec::core_only();
        let retrieved = service
            .get(&live_target(), &uri(VEHICLE), &params, &context, SourceAnswers::Absent)
            .await
            .expect("the window holds data");
        let queried = service
            .query(
                &live_target(),
                &params,
                &PageWindow::unbounded(),
                CountPolicy::Omit,
                QueryReading {
                    context: &context,
                    language_targeting: LanguageTargeting::Specification,
                },
                ContributedEntities::default(),
            )
            .await
            .expect("a readable page");
        for history in [vec![retrieved.history], queried.entities] {
            let [TemporalHistory::Instances(document)] = history.as_slice() else {
                panic!("one history of instances: {history:?}");
            };
            assert_eq!(document.instance_count(), 1, "{pick:?} {omit:?}");
        }
    }
}

/// What a part gives the Entity, whose data in the window the parts of all holders
/// are asked for together. A removal is an event of the Scope at its `deletedAt`
/// (clause 4.5.7), and an aggregate is of no Scope.
#[tokio::test]
async fn a_part_without_data_in_the_window_still_gives_its_scope() {
    let listing = TemporalQueryParameters::clone(&after_2020(None));
    let counting = TemporalQueryParameters {
        format: Some(WrittenValue::Supported(TemporalFormat::AggregatedValues)),
        aggr_methods: Some(vec![AggrMethod::TotalCount]),
        ..listing.clone()
    };
    let speed = "https://example.com/speed";
    let level = || observed("speed", [1], StreamExtent::Whole);
    for (rows, params, pick, expected) in [
        (vec![set(-2)], &listing, vec![], "scope in force"),
        (vec![set(-2)], &listing, vec!["scope"], "scope in force"),
        (vec![set(-2)], &listing, vec!["id", "type", speed], "without data"),
        (vec![removed(-2)], &listing, vec![], "scope in force"),
        (vec![removed(1)], &listing, vec![], "answering"),
        (vec![removed(1)], &listing, vec!["id", "type", speed], "answering"),
        (level(), &listing, vec!["scope"], "left no member"),
        (level(), &listing, vec![speed], "answering"),
        (vec![set(-2)], &counting, vec!["id", "type", speed], "without data"),
        (vec![set(1)], &counting, vec!["id", "type", speed], "without data"),
        (vec![set(1)], &counting, vec![], "without data"),
        (level(), &counting, vec!["id", "type", "https://example.com/fuel"], "answering"),
    ] {
        let part = paging_service(rows.clone())
            .held_part(
                &live_target(),
                &uri(VEHICLE),
                &projecting(params, &pick, &[]),
                &ContextSpec::core_only(),
                SourceAnswers::Absent,
            )
            .await
            .expect("the part reads");
        let told = match part {
            HeldPart::Answering(_) => "answering",
            HeldPart::LeftNoMember(_) => "left no member",
            HeldPart::ScopeInForce(scope) => {
                assert!(scope.types().is_empty(), "the part names its Scope alone");
                assert_eq!(scope.instance_count(), 1);
                "scope in force"
            }
            HeldPart::WithoutData => "without data",
        };
        assert_eq!(told, expected, "{rows:?} under {pick:?}");
    }
}
