use crate::executor::{
    captured_pass::CapturePass,
    history_fixture::{answer, at, identifier, recorded},
    merged_last_n::MergedLastN,
    merged_page::{PageParts, PageSelection, ReducedPage, reduced_page},
    settled_stretch::SettledStretch,
    split_verdict::SplitVerdict,
    temporal_capture::TemporalCapture,
    temporal_double::judging,
    translation::temporal_parameters,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{expanded_registration_filters::ExpandedRegistrationFilters, split_entities::SplitEntities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    split_filter::LeafTruths,
    temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        window::TimeInterval,
    },
};
use andromeda_ngsi_ld_request::query::temporal::operation::TemporalQueryOperation;
use andromeda_temporal::{local_in_effect::LocalInEffect, query_reading::QueryReading, split_settlement::AnsweredParts};
use chrono::Datelike;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

const LEVEL: &str = "https://example.com/level";
const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";
const ZONE: &str = "https://example.com/zone";

/// The members of an instance of the family `family` observed on `day` of
/// January 2024.
fn instance(family: &str, day: u32, value: &Value) -> Value {
    json!({
        "@type": [format!("https://uri.etsi.org/ngsi-ld/{family}")],
        "https://uri.etsi.org/ngsi-ld/hasValue": [value],
        "https://uri.etsi.org/ngsi-ld/observedAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-01-{day:02}T00:00:00Z")}]
    })
}

/// A Property of `value` observed on `day`.
fn property(value: impl Into<Value>, day: u32) -> Value {
    instance("Property", day, &json!({"@value": value.into()}))
}

/// `property`, recorded as the instance `name`.
fn named(mut property: Value, name: &str) -> Value {
    property["https://uri.etsi.org/ngsi-ld/instanceId"] = json!([{"@id": format!("urn:ngsi-ld:instance:{name}")}]);
    property
}

/// A point `latitude` degrees north on the meridian of 4.5 observed on `day`.
fn located(latitude: f64, day: u32) -> Value {
    let point = json!({
        "@type": ["https://purl.org/geojson/vocab#Point"],
        "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 4.5}, {"@value": latitude}]}]
    });
    instance("GeoProperty", day, &point)
}

/// The days `document` holds an instance of the attribute `name` of.
fn days(document: &TemporalDocument, name: &str) -> Vec<u32> {
    let held = document.instances().filter(|(held, _)| held.as_str() == name);
    held.filter_map(|(_, instance)| instance.observed_at()?.as_set().map(|observed| observed.get().day()))
        .collect()
}

/// What a capture of the split query `query` writes, `lastN` aside, stores of
/// vehicle 1, held here as `held_here` and by a source as `answered`, whose
/// `last_n` the merged entity is held to. Each filter leaf holds over the part
/// here as `truths` say.
async fn stored(query: &Value, last_n: Option<u32>, truths: &[bool], (held_here, answered): (&Value, &Value)) -> Vec<TemporalDocument> {
    let mut written = query.clone();
    written["type"] = json!("Query");
    written["entities"] = json!([{"type": "https://example.com/Vehicle"}]);
    written["temporalQ"] = json!({"timerel": "after", "timeAt": "2024-01-01T00:00:00Z"});
    if let Some(last_n) = last_n {
        written["temporalQ"]["lastN"] = json!(last_n);
    }
    let temporal = judging([(identifier(1), LeafTruths::from_vec(truths.to_vec()))]);
    let params = temporal_parameters(sonic_rs::from_str(&written.to_string()).expect("a query"))
        .and_then(|params| params.admit(TemporalQueryOperation::Query, temporal.linked_retrieval(), temporal.filter_admission()))
        .expect("a query validation admits");
    let (held_here, answered) = (recorded(1, held_here), recorded(1, answered));
    let context = ContextSpec::core_only();
    let reading = QueryReading {
        context: &context,
        language_targeting: temporal.language_targeting(),
    };
    let parts = AnsweredParts {
        in_window: vec![&answered],
        in_effect: Vec::new(),
    };
    let settlement = temporal
        .settle_split_filters(&ContextTarget::Live, &params, reading, &parts, &LocalInEffect::default())
        .await
        .expect("the filters are judged");
    let verdict = SplitVerdict::new(ContributedEntities::new([identifier(1)], ContributedRendering::WholeWindow), settlement);
    assert!(verdict.keeps(&identifier(1)), "the filters select the entity");
    let (answered, held_here) = (vec![answer(vec![answered])], vec![TemporalHistory::Instances(held_here)]);
    let every_part = answered.iter().flat_map(|answer| &answer.entities).chain(&held_here);
    let selected = temporal.selected_by_a_part(every_part, &params, &context).await.expect("the names expand");
    let projection = temporal.request_projection(&params, &context).await.expect("the names expand");
    let interval = TimeInterval::After(at(1));
    let capture = TemporalCapture {
        target: &ContextTarget::Live,
        snapshot_id: &identifier(9),
        index: 0,
        params: &params,
        interval,
        context: &context,
        filters: &ExpandedRegistrationFilters::default(),
        split: SplitEntities::Split,
    };
    let pass = CapturePass {
        params: &params,
        interval,
        settled: SettledStretch::new(None, params.timeproperty_or_default()),
        verdict: &verdict,
    };
    let selection = PageSelection {
        selected: &selected,
        projection: &projection,
    };
    let mut merged_last_n = params.last_n.map(|last_n| MergedLastN::new(last_n, params.timeproperty_or_default()));
    match reduced_page(&temporal, &capture, pass, PageParts { held_here, answered }, selection, merged_last_n.as_mut()).await {
        Ok(ReducedPage::Stored(documents)) => documents,
        Ok(ReducedPage::Ended(failure)) => panic!("the query failed: {failure:?}"),
        Err(error) => panic!("the preparation restarts: {error}"),
    }
}

/// The days of the attribute `name` a capture stores of vehicle 1, as
/// [`stored`] runs it.
async fn stored_days(query: Value, last_n: Option<u32>, truths: &[bool], parts: (&Value, &Value), name: &str) -> Vec<u32> {
    let documents = stored(&query, last_n, truths, parts).await;
    assert_eq!(documents.len(), 1, "{query}");
    days(&documents[0], name)
}

/// Clause 5.7.4.4 includes "only the Attribute instances (up to lastN) [...]
/// which meet the temporal, query and geoquery restrictions". Of the levels 1
/// and 9 held here and 8 and 2 at a source, `level>5` leaves the 9 and the 8,
/// and the last of them is the 8.
#[tokio::test]
async fn a_split_filter_narrows_the_merged_instances_and_last_n_counts_what_is_left() {
    let held_here = json!({LEVEL: [property(1, 1), property(9, 2)]});
    let answered = json!({LEVEL: [property(8, 3), property(2, 4)]});
    let filtered = json!({"q": format!("\"{LEVEL}\">5")});
    for (last_n, kept) in [(None, vec![2, 3]), (Some(1), vec![3]), (Some(3), vec![2, 3])] {
        assert_eq!(
            stored_days(filtered.clone(), last_n, &[true], (&held_here, &answered), LEVEL).await,
            kept,
            "lastN {last_n:?}"
        );
    }
}

/// Clause 5.7.4.4: "those geospatial restrictions shall be checked against the
/// `GeoProperty` instances". The points on days 1 and 3 lie 500 m from the
/// reference and the ones on days 2 and 4 hundreds of kilometres away.
#[tokio::test]
async fn a_geoquery_narrows_the_merged_instances_of_its_geo_property() {
    let held_here = json!({LOCATION: [located(52.5045, 1), located(60.6, 2)]});
    let answered = json!({LOCATION: [located(52.5045, 3), located(60.6, 4)]});
    let near = json!({"geoQ": {"georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": [4.5, 52.5]}});
    for (last_n, kept) in [(None, vec![1, 3]), (Some(1), vec![3])] {
        assert_eq!(
            stored_days(near.clone(), last_n, &[true], (&held_here, &answered), LOCATION).await,
            kept,
            "lastN {last_n:?}"
        );
    }
}

/// A Scope query selects entities and leaves out no instance (clause 4.19), and
/// a filter over an Attribute `attrs` does not list selects without narrowing
/// the listed one. The Attribute it reads is not stored (clause 5.7.4.5).
#[tokio::test]
async fn a_filter_over_an_unlisted_attribute_keeps_every_instance_of_the_listed_one() {
    let held_here = json!({LEVEL: [property(1, 1)], ZONE: [property("north", 1)]});
    let answered = json!({LEVEL: [property(2, 2)], ZONE: [property("south", 2)]});
    let query = json!({"attrs": [LEVEL], "q": format!("\"{ZONE}\"==\"south\"")});
    let documents = stored(&query, None, &[false], (&held_here, &answered)).await;
    assert_eq!(
        documents
            .iter()
            .map(|document| (days(document, LEVEL), days(document, ZONE)))
            .collect::<Vec<_>>(),
        [(vec![1, 2], vec![])]
    );
}

/// A filter reads the instances of every dataset, and clause 5.7.4.4 keeps those
/// of the named one before it counts `lastN`: the last of them is the 8, though
/// the 9 of the default dataset is observed later.
#[tokio::test]
async fn last_n_counts_the_instances_of_the_named_dataset() {
    let mut in_dataset = property(8, 3);
    in_dataset["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": "urn:ngsi-ld:Dataset:a"}]);
    let held_here = json!({LEVEL: [property(9, 4)]});
    let answered = json!({LEVEL: [in_dataset]});
    let query = json!({"datasetId": ["urn:ngsi-ld:Dataset:a"], "q": format!("\"{LEVEL}\">5")});
    assert_eq!(stored_days(query, Some(1), &[true], (&held_here, &answered), LEVEL).await, [3]);
}

/// `level<2;level>8` selects an entity whose levels of 1 and 9 meet it together,
/// and neither meets it alone: the entity is stored without an instance, as the
/// query answers it by its `id` and `type`.
#[tokio::test]
async fn an_entity_the_filters_leave_no_instance_is_stored_without_one() {
    let answered = json!({LEVEL: [property(1, 1), property(9, 2)]});
    let query = json!({"q": format!("\"{LEVEL}\"<2;\"{LEVEL}\">8")});
    for last_n in [None, Some(1)] {
        let documents = stored(&query, last_n, &[false, false], (&json!({}), &answered)).await;
        let left: Vec<_> = documents
            .iter()
            .map(|document| (document.id().cloned(), document.types().len(), document.instance_count()))
            .collect();
        assert_eq!(left, [(Some(identifier(1)), 1, 0)], "lastN {last_n:?}");
    }
}

/// Clause 4.5.5.3 provides the version observed later, so the filters are not
/// met by the older one another holder has: the 9 of day 1 gives way to the 3 of
/// day 5, which `level>5` leaves out.
#[tokio::test]
async fn a_version_the_merge_replaced_is_not_stored_for_meeting_the_filters() {
    let held_here = json!({LEVEL: [named(property(9, 1), "x"), property(7, 2)]});
    let answered = json!({LEVEL: [named(property(3, 5), "x")]});
    let query = json!({"q": format!("\"{LEVEL}\">5")});
    assert_eq!(stored_days(query, None, &[true], (&held_here, &answered), LEVEL).await, [2]);
}
