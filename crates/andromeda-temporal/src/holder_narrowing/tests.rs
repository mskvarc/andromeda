use crate::{
    answered_fixture::answered,
    query_reading::QueryReading,
    stub_broker::{StubBroker, admitted, live_target, service},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::filter::language_targeting::LanguageTargeting;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// One instance of `value` observed at `hour` o'clock, in the dataset `dataset` when
/// given.
fn instance(value: &Value, hour: u32, dataset: Option<&str>) -> Value {
    let mut instance = json!({"type": "Property", "value": value, "observedAt": format!("2030-01-01T{hour:02}:00:00Z")});
    if let Some(dataset) = dataset {
        instance["datasetId"] = json!(dataset);
    }
    instance
}

/// The name of each Attribute the source leaves of the vehicle and the hours of its
/// instances, `None` where it leaves no vehicle, asked with `parameters`.
async fn left(parameters: &str, vehicle: &Value) -> Option<Vec<String>> {
    let written = format!("type=Vehicle&timerel=after&timeAt=2030-01-01T00:00:00Z&{parameters}");
    let params: TemporalQueryParameters = form::from_str(&written).expect("a valid temporal query");
    let mut part = vec![TemporalHistory::Instances(answered(vehicle).await)];
    let reading = QueryReading {
        context: &ContextSpec::none(),
        language_targeting: LanguageTargeting::Specification,
    };
    service(StubBroker::new([]))
        .narrow_as_its_holder(&live_target(), &admitted(params), reading, &mut part)
        .await
        .expect("the part is narrowed");
    let document = part.first()?.instances()?;
    let mut left: Vec<String> = document
        .axis_instances()
        .map(|(name, instance)| {
            let hour = instance.observed_at().and_then(|observed| observed.as_set()).map(ToString::to_string);
            let name = name.as_str().rsplit('/').next().unwrap_or_default().to_owned();
            format!("{name} {}", hour.unwrap_or_default().get(11..13).unwrap_or_default())
        })
        .collect();
    left.sort_unstable();
    Some(left)
}

/// Clause 5.7.4.4 includes "only the Attribute instances [...] which meet the temporal,
/// query and geoquery restrictions", so an instance of an Attribute the filter names
/// goes where the filter does not hold with it alone, wherever in the history the
/// instances of the other Attributes lie. The filter reads every dataset.
#[tokio::test]
async fn a_part_keeps_what_its_source_answers_a_filter_with() {
    let vehicle = json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [
            instance(&json!(60), 8, None),
            instance(&json!(10), 9, None),
            instance(&json!(70), 20, None),
            instance(&json!(80), 21, Some("urn:ngsi-ld:Dataset:a"))
        ],
        "name": [instance(&json!("x"), 19, Some("urn:ngsi-ld:Dataset:a")), instance(&json!("y"), 10, None)],
        "gender": [instance(&json!("z"), 9, None), instance(&json!("z"), 22, None)]
    });
    let (speed, name) = (
        "%22https%3A%2F%2Fexample.com%2Fspeed%22",
        "%22https%3A%2F%2Furi.etsi.org%2Fngsi-ld%2Fdefault-context%2Fname%22",
    );
    let gender = "attrs=https%3A%2F%2Fexample.com%2Fgender";
    for (parameters, expected) in [
        (
            format!("q={speed}%3E50"),
            Some(vec!["gender 09", "gender 22", "name 10", "name 19", "speed 08", "speed 20", "speed 21"]),
        ),
        (
            format!("q={speed}%3E50%7C{name}%3D%3D%22x%22"),
            Some(vec![
                "gender 09",
                "gender 22",
                "name 10",
                "name 19",
                "speed 08",
                "speed 09",
                "speed 20",
                "speed 21",
            ]),
        ),
        (
            format!("q={speed}%3E50%3B{name}%3D%3D%22x%22"),
            Some(vec!["gender 09", "gender 22", "name 19", "speed 08", "speed 20", "speed 21"]),
        ),
        (format!("q={speed}%3E50&{gender}"), Some(vec!["gender 09", "gender 22"])),
        (format!("q={speed}%3E50&attrs=https%3A%2F%2Fexample.com%2Fnone"), None),
        (
            String::from("scopeQ=%2Fa"),
            Some(vec![
                "gender 09",
                "gender 22",
                "name 10",
                "name 19",
                "speed 08",
                "speed 09",
                "speed 20",
                "speed 21",
            ]),
        ),
    ] {
        let expected: Option<Vec<String>> = expected.map(|left| left.into_iter().map(ToOwned::to_owned).collect());
        assert_eq!(left(&parameters, &vehicle).await, expected, "{parameters}");
    }
}
