use crate::{
    answered_fixture::answered,
    append_intent::TemporalObservationIdentity,
    local_versions::{HeldVersion, LocalVersions, SoughtVersions, sought_versions},
    query_reading::QueryReading,
    stub_broker::{StubBroker, admitted, live_target, service_over, uri},
};
use andromeda_context_commit::{write_id::WriteId, write_ordinal::WriteOrdinal};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, instance_identity::InstanceIdentity};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

const VEHICLE: &str = "urn:ngsi-ld:Vehicle:1";

fn attribute(term: &str) -> AttributeName {
    format!("https://example.com/{term}").parse().expect("an attribute name")
}

/// The observation at the place `position` of the write 1.
fn observation(position: u32) -> TemporalObservationIdentity {
    TemporalObservationIdentity {
        write_id: WriteId::from_uuid(Uuid::from_u128(1)),
        ordinal: WriteOrdinal::at(position),
    }
}

/// The version held at the place `position` of the write 1, of the instance `id`
/// of the `speed` of the vehicle, observed at `hour` o'clock.
fn held(position: u32, id: &str, hour: u32) -> HeldVersion {
    let observed_at = format!("2030-01-01T{hour:02}:00:00Z").parse().expect("an instant");
    HeldVersion::new(
        (uri(VEHICLE), attribute("speed")),
        InstanceIdentity::from_identifier(uri(id)),
        (Some(observed_at), Some(observed_at)),
        observation(position),
    )
    .expect("a version that reads")
}

/// One speed observed at `hour` o'clock, named `id` when given.
fn speed(id: Option<&str>, hour: u32) -> Value {
    let mut speed = json!({"type": "Property", "value": hour, "observedAt": format!("2030-01-01T{hour:02}:00:00Z")});
    if let Some(id) = id {
        speed["instanceId"] = json!(id);
    }
    speed
}

/// What a source answered of the vehicle.
async fn part(speeds: Vec<Value>) -> TemporalDocument {
    answered(&json!({
        "id": VEHICLE,
        "type": "Vehicle",
        "speed": speeds,
        "scope": [{"type": "Property", "value": "/a", "observedAt": "2030-01-01T08:00:00Z"}],
    }))
    .await
}

/// The `instanceId`s of the speeds `part` holds.
fn names(part: &TemporalDocument) -> Vec<String> {
    part.axis_instances()
        .filter_map(|(_, instance)| instance.instance_id().map(ToString::to_string))
        .collect()
}

/// Only an `instanceId` makes two instances versions of one, so the store is asked
/// for those alone, by the Attribute they are of.
#[tokio::test]
async fn the_versions_of_the_named_instances_are_looked_for() {
    let first = part(vec![speed(Some("urn:i:1"), 8), speed(None, 9)]).await;
    let second = part(vec![speed(Some("urn:i:2"), 10)]).await;
    assert_eq!(
        sought_versions([&first, &second].into_iter()),
        [SoughtVersions {
            entity_id: uri(VEHICLE),
            attribute_name: attribute("speed"),
            identities: ["urn:i:1", "urn:i:2"].map(|id| InstanceIdentity::from_identifier(uri(id))).to_vec(),
        }]
    );
    assert_eq!(sought_versions([&part(vec![speed(None, 9)]).await].into_iter()), []);
}

/// Clause 5.7.3.4 keeps the named datasets of the merged entity. Without one the
/// part read here has every version the store holds, and nothing further is read. A
/// version the filters leave out of that part takes the place of none.
#[tokio::test]
async fn versions_are_looked_for_where_the_part_here_may_lack_one() {
    for (raw, answer, reads, stands) in [
        ("datasetId=urn:ngsi-ld:Dataset:a", speed(Some("urn:i:1"), 8), 1, false),
        ("lastN=2&timeproperty=modifiedAt", speed(Some("urn:i:1"), 8), 1, false),
        ("datasetId=urn:ngsi-ld:Dataset:a&q=speed%3E50", speed(Some("urn:i:1"), 8), 1, true),
        ("datasetId=urn:ngsi-ld:Dataset:a", speed(None, 8), 0, true),
        ("lastN=2", speed(Some("urn:i:1"), 8), 0, true),
        ("", speed(Some("urn:i:1"), 8), 0, true),
    ] {
        let params: TemporalQueryParameters = form::from_str(raw).expect("a valid temporal query");
        let broker = Arc::new(StubBroker::new([]).holding_versions(vec![held(0, "urn:i:1", 20)]));
        let mut answer = part(vec![answer]).await;
        let service = service_over(Arc::clone(&broker), None);
        let reading = QueryReading {
            context: &ContextSpec::core_only(),
            language_targeting: service.language_targeting(),
        };
        let versions = service
            .versions_beside_the_part(&live_target(), &admitted(params), reading, [&answer].into_iter())
            .await
            .expect("the versions are read");
        assert_eq!(broker.version_reads(), reads, "{raw}");
        versions.settle(&mut answer);
        assert_eq!(answer.axis_instances().count() == 1, stands, "{raw}");
    }
}

/// A held version gives way to a later one alone, and is then left out of what is
/// held here by the observation that recorded it.
#[tokio::test]
async fn a_held_version_is_replaced_by_a_later_one() {
    let versions = LocalVersions::of(vec![held(0, "urn:i:1", 8), held(1, "urn:i:2", 9), held(2, "urn:i:3", 10)]);
    let answer = part(vec![speed(Some("urn:i:1"), 12), speed(Some("urn:i:2"), 9), speed(Some("urn:i:3"), 7)]).await;
    let replaced = versions.replaced_by([&answer].into_iter());
    assert_eq!(replaced.observations(), [observation(0)]);
    let mut here = part(vec![speed(Some("urn:i:1"), 8), speed(Some("urn:i:2"), 9), speed(None, 9)]).await;
    replaced.leave_out_of(&mut here);
    assert_eq!(names(&here), ["urn:i:2"]);
    assert_eq!(here.axis_instances().count(), 2);
    assert_eq!(LocalVersions::default().replaced_by([&answer].into_iter()).observations(), []);
}
