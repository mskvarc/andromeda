//! The levels of vehicle 1 and the queries for them the capture tests run, and
//! the reduction of a page they run them through.

use crate::executor::{
    branch_histories::SettledDocument,
    captured_pass::CapturePass,
    history_fixture::{at, identifier},
    merged_page::{OtherPages, PageParts, PageSelection, ReducedPage, reduced_page},
    scopes_held_here::scopes_taken_here,
    settled_stretch::SettledStretch,
    split_verdict::SplitVerdict,
    temporal_capture::TemporalCapture,
    translation::temporal_parameters,
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_federation::{expanded_registration_filters::ExpandedRegistrationFilters, split_entities::SplitEntities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::{
    document::{
        instance_document::InstanceDocument,
        slot::Slot,
        written_value::{ValueSlot, WrittenValue},
    },
    expanded_value::ExpandedValue,
    literal::LiteralValue,
};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_request::query::temporal::{admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use andromeda_temporal::service::TemporalService;
use chrono::Datelike;
use sonic_rs::{JsonContainerTrait, Value, json};

/// The attribute the levels are of.
pub(super) const LEVEL: &str = "https://example.com/level";

/// The branch a Snapshot is captured into.
pub(super) fn staging_branch() -> SnapshotTarget {
    let key = SnapshotKey::try_from(1).expect("a positive key");
    SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:1".parse().expect("a valid identifier"))
}

/// The members of an instance of the family `family` observed on `day` of
/// January 2024.
pub(super) fn instance(family: &str, day: u32, value: &Value) -> Value {
    json!({
        "@type": [format!("https://uri.etsi.org/ngsi-ld/{family}")],
        "https://uri.etsi.org/ngsi-ld/hasValue": [value],
        "https://uri.etsi.org/ngsi-ld/observedAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-01-{day:02}T00:00:00Z")}]
    })
}

/// A Property of `value` observed on `day`.
pub(super) fn property(value: impl Into<Value>, day: u32) -> Value {
    instance("Property", day, &json!({"@value": value.into()}))
}

/// `property`, recorded as the instance `name`.
pub(super) fn named(mut property: Value, name: &str) -> Value {
    property["https://uri.etsi.org/ngsi-ld/instanceId"] = json!([{"@id": format!("urn:ngsi-ld:instance:{name}")}]);
    property
}

/// The query for the vehicles observed since January 2024 that `members` writes,
/// with `lastN`.
pub(super) fn query(temporal: &TemporalService, members: &Value, last_n: Option<u32>) -> AdmittedTemporalRequest {
    let mut written = json!({
        "type": "Query",
        "entities": [{"type": "https://example.com/Vehicle"}],
        "temporalQ": {"timerel": "after", "timeAt": "2024-01-01T00:00:00Z"}
    });
    for (name, member) in members.as_object().expect("the members of a query") {
        if name == "timeproperty" {
            written["temporalQ"][name] = member.clone();
        } else {
            written[name] = member.clone();
        }
    }
    if let Some(last_n) = last_n {
        written["temporalQ"]["lastN"] = json!(last_n);
    }
    temporal_parameters(sonic_rs::from_str(&written.to_string()).expect("a query"))
        .and_then(|params| params.admit(TemporalQueryOperation::Query, temporal.linked_retrieval(), temporal.filter_admission()))
        .expect("a query validation admits")
}

/// The one pass of a capture of `params`, the split filters decided as `verdict`
/// says.
pub(super) fn whole_pass<'p>(params: &'p AdmittedTemporalRequest, verdict: &'p SplitVerdict) -> CapturePass<'p> {
    CapturePass {
        params,
        interval: TimeInterval::After(at(1)),
        settled: SettledStretch::whole(params.timeproperty_or_default()),
        verdict,
    }
}

/// What the page of `pass` that holds `parts` stores beside what `others` did.
pub(super) async fn reduced(temporal: &TemporalService, pass: CapturePass<'_>, parts: PageParts<'_>, others: OtherPages<'_>) -> Vec<SettledDocument> {
    let context = ContextSpec::core_only();
    let every_part = parts.answered.iter().flat_map(|answer| &answer.entities).chain(&parts.held_here);
    let selected = temporal.selected_by_a_part(every_part, pass.params, &context).await.expect("the names expand");
    let projection = temporal.request_projection(pass.params, &context).await.expect("the names expand");
    let capture = TemporalCapture {
        branch: &staging_branch(),
        snapshot_id: &identifier(9),
        index: 0,
        params: pass.params,
        interval: TimeInterval::After(at(1)),
        context: &context,
        filters: &ExpandedRegistrationFilters::default(),
        split: SplitEntities::Split,
        scopes_here: scopes_taken_here(temporal, &ContextTarget::Live, pass.params, &context)
            .await
            .expect("the names expand"),
    };
    let selection = PageSelection {
        selected: &selected,
        projection: &projection,
    };
    match reduced_page(temporal, &capture, pass, parts, selection, others).await {
        Ok(ReducedPage::Stored(documents)) => documents,
        Ok(ReducedPage::Ended(failure)) => panic!("the query failed: {failure:?}"),
        Err(error) => panic!("the preparation restarts: {error}"),
    }
}

/// The day a level was observed on, 0 without one, and its value.
pub(super) fn level(instance: &InstanceDocument) -> (u32, i64) {
    let day = instance.observed_at().and_then(Slot::as_set).map_or(0, |observed| observed.get().day());
    let ValueSlot::Set(WrittenValue::Value(values)) = instance.value() else {
        panic!("a level has a value: {instance:?}");
    };
    let Some(ExpandedValue::Literal(literal)) = values.first() else {
        panic!("a level is a number: {instance:?}");
    };
    let LiteralValue::Number(number) = literal.value() else {
        panic!("a level is a number: {instance:?}");
    };
    let value = number.to_string().parse().expect("a whole number");
    (day, value)
}

/// `property`, modified on `day` of February.
pub(super) fn modified(property: Value, day: u32) -> Value {
    recorded_on(property, "modifiedAt", day)
}

/// `property`, created on `day` of February.
pub(super) fn created(property: Value, day: u32) -> Value {
    recorded_on(property, "createdAt", day)
}

/// `property` with the Temporal Property `member` on `day` of February.
fn recorded_on(mut property: Value, member: &str, day: u32) -> Value {
    let instant = json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-02-{day:02}T00:00:00Z")}]);
    property[format!("https://uri.etsi.org/ngsi-ld/{member}").as_str()] = instant;
    property
}
