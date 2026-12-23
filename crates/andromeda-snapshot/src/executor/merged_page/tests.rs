use crate::executor::{
    captured_pass::CapturePass,
    history_fixture::{answer, at, identifier, recorded},
    merged_last_n::MergedLastN,
    merged_page::{OtherPages, PageParts, PageSelection, ReducedPage, reduced_page},
    settled_stretch::SettledStretch,
    split_verdict::SplitVerdict,
    stored_versions::{LaterVersions, StoredVersions},
    temporal_capture::TemporalCapture,
    temporal_double::judging,
    translation::temporal_parameters,
};
use andromeda_context_space::context_target::ContextTarget;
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
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    split_filter::LeafTruths,
    temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        window::TimeInterval,
    },
};
use andromeda_ngsi_ld_request::query::temporal::{admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use andromeda_temporal::{local_in_effect::LocalInEffect, query_reading::QueryReading, service::TemporalService, split_settlement::AnsweredParts};
use chrono::Datelike;
use pretty_assertions::assert_eq;
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};
use std::collections::HashSet;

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

/// The query for the vehicles observed since January 2024 that `members` writes,
/// with `lastN`.
fn query(temporal: &TemporalService, members: &Value, last_n: Option<u32>) -> AdmittedTemporalRequest {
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

/// What the page of a capture of `params` that holds `parts` stores beside what
/// `others` did, the split filters decided as `verdict` says.
async fn reduced(
    temporal: &TemporalService,
    params: &AdmittedTemporalRequest,
    verdict: &SplitVerdict,
    parts: PageParts,
    others: OtherPages<'_>,
) -> Vec<TemporalDocument> {
    let context = ContextSpec::core_only();
    let every_part = parts.answered.iter().flat_map(|answer| &answer.entities).chain(&parts.held_here);
    let selected = temporal.selected_by_a_part(every_part, params, &context).await.expect("the names expand");
    let projection = temporal.request_projection(params, &context).await.expect("the names expand");
    let interval = TimeInterval::After(at(1));
    let capture = TemporalCapture {
        target: &ContextTarget::Live,
        snapshot_id: &identifier(9),
        index: 0,
        params,
        interval,
        context: &context,
        filters: &ExpandedRegistrationFilters::default(),
        split: SplitEntities::Split,
    };
    let pass = CapturePass {
        params,
        interval,
        settled: SettledStretch::new(None, params.timeproperty_or_default()),
        verdict,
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

/// What a capture of the split query `members` writes stores of vehicle 1, held
/// here as `held_here` and by a source as `answered`, the merged entity held to
/// `last_n`. Each filter leaf holds over the part here as `truths` say.
async fn stored(members: &Value, last_n: Option<u32>, truths: &[bool], (held_here, answered): (&Value, &Value)) -> Vec<TemporalDocument> {
    let temporal = judging([(identifier(1), LeafTruths::from_vec(truths.to_vec()))]);
    let params = query(&temporal, members, last_n);
    let answered = recorded(1, answered);
    let reading = QueryReading {
        context: &ContextSpec::core_only(),
        language_targeting: temporal.language_targeting(),
    };
    let every_part = AnsweredParts {
        in_window: vec![&answered],
        in_effect: Vec::new(),
    };
    let settlement = temporal
        .settle_split_filters(&ContextTarget::Live, &params, reading, &every_part, &LocalInEffect::default())
        .await
        .expect("the filters are judged");
    let verdict = SplitVerdict::new(ContributedEntities::new([identifier(1)], ContributedRendering::WholeWindow), settlement);
    assert!(verdict.keeps(&identifier(1)), "the filters select the entity");
    let parts = PageParts {
        held_here: vec![TemporalHistory::Instances(recorded(1, held_here))],
        answered: vec![answer(vec![answered])],
    };
    let mut merged_last_n = params.last_n.map(|last_n| MergedLastN::new(last_n, params.timeproperty_or_default()));
    let others = OtherPages {
        last_n: merged_last_n.as_mut(),
        versions: &mut StoredVersions::default(),
        later: LaterVersions::OfNone,
    };
    reduced(&temporal, &params, &verdict, parts, others).await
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

/// One page of the parts of vehicle 1: the levels held here, and those each
/// source answered.
type LevelPage = (Vec<Value>, Vec<Vec<Value>>);

/// The levels the Snapshot's branch holds of vehicle 1, oldest first, by the day
/// each was observed on, once a capture `members` writes, held to `last_n`,
/// stored `pages`. A write into the branch replaces the instance its
/// `instanceId` names.
async fn branch_after(members: &Value, last_n: Option<u32>, pages: Vec<LevelPage>) -> Vec<(u32, i64)> {
    let temporal = judging([]);
    let params = query(&temporal, members, last_n);
    let mut merged_last_n = params.last_n.map(|last_n| MergedLastN::new(last_n, params.timeproperty_or_default()));
    let mut versions = StoredVersions::default();
    let mut branch: Vec<InstanceDocument> = Vec::new();
    let vehicle = HashSet::from([identifier(1)]);
    let last = pages.len() - 1;
    for (index, (held_here, answered)) in pages.into_iter().enumerate() {
        let part = |levels: Vec<Value>| (!levels.is_empty()).then(|| recorded(1, &json!({LEVEL: levels})));
        let parts = PageParts {
            held_here: part(held_here).map(TemporalHistory::Instances).into_iter().collect(),
            answered: answered.into_iter().filter_map(part).map(|levels| answer(vec![levels])).collect(),
        };
        let others = OtherPages {
            last_n: merged_last_n.as_mut(),
            versions: &mut versions,
            later: if index == last { LaterVersions::OfNone } else { LaterVersions::Of(&vehicle) },
        };
        for document in reduced(&temporal, &params, &SplitVerdict::default(), parts, others).await {
            for (_, instance) in document.instances() {
                branch.retain(|held| held.instance_id().is_none() || held.instance_id() != instance.instance_id());
                branch.push(instance.clone());
            }
        }
    }
    let mut levels: Vec<(u32, i64)> = branch.iter().map(level).collect();
    levels.sort_unstable();
    levels
}

/// The day a level was observed on, 0 without one, and its value.
fn level(instance: &InstanceDocument) -> (u32, i64) {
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
fn modified(mut property: Value, day: u32) -> Value {
    property["https://uri.etsi.org/ngsi-ld/modifiedAt"] =
        json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-02-{day:02}T00:00:00Z")}]);
    property
}

/// Clause 4.5.5.3 provides the version observed later. Read backwards, the 2 of
/// day 20 is stored first and the 1 of day 8 comes with the older instances of
/// another holder. The instance counts once, so the 5 instances fit `lastN` 5.
#[tokio::test]
async fn a_later_page_neither_replaces_a_more_current_version_nor_counts_the_instance_again() {
    let recent = || vec![property(5, 18), property(5, 19)];
    let older = || vec![named(property(1, 8), "x"), property(5, 9)];
    let current = || vec![named(property(2, 20), "x")];
    let oldest = || vec![property(5, 7)];
    let kept = [(7, 5), (9, 5), (18, 5), (19, 5), (20, 2)];
    for (held_by, pages) in [
        ("this broker", vec![(current(), vec![recent()]), (oldest(), vec![older()])]),
        ("the source", vec![(recent(), vec![current()]), (older(), vec![oldest()])]),
        ("another source", vec![(vec![], vec![current(), recent()]), (oldest(), vec![vec![], older()])]),
    ] {
        assert_eq!(branch_after(&json!({}), Some(5), pages.clone()).await, kept, "held later by {held_by}");
        assert_eq!(branch_after(&json!({}), Some(4), pages).await, kept[1..], "held later by {held_by}");
    }
}

/// A page that brings nothing but an older version stores nothing.
#[tokio::test]
async fn a_page_left_without_an_instance_of_a_stored_entity_is_not_written() {
    let temporal = judging([]);
    let params = query(&temporal, &json!({}), None);
    let mut versions = StoredVersions::default();
    versions.remember(&[recorded(1, &json!({LEVEL: [named(property(2, 20), "x")]}))], LaterVersions::OfEvery);
    let parts = PageParts {
        held_here: vec![TemporalHistory::Instances(recorded(1, &json!({LEVEL: [named(property(1, 11), "x")]})))],
        answered: Vec::new(),
    };
    let others = OtherPages {
        last_n: None,
        versions: &mut versions,
        later: LaterVersions::OfNone,
    };
    assert_eq!(reduced(&temporal, &params, &SplitVerdict::default(), parts, others).await, []);
}

/// Without `lastN` the pages run forwards, and the first stores all a source
/// answered. A version held here on a later page takes the place of an older one
/// alone.
#[tokio::test]
async fn a_later_page_held_here_replaces_an_older_version_alone() {
    for (answered_on, kept) in [(20, [(1, 5), (20, 2)]), (8, [(1, 5), (11, 1)])] {
        let pages = vec![
            (vec![property(5, 1)], vec![vec![named(property(2, answered_on), "x")]]),
            (vec![named(property(1, 11), "x")], vec![]),
        ];
        assert_eq!(branch_after(&json!({}), None, pages).await, kept, "answered on day {answered_on}");
    }
}

/// Where `observedAt` doesn't decide, the version modified later is the current
/// one. Where it does, the one observed later is, though a page of a query over
/// `modifiedAt` brings it after the other: it takes the place of that one, which
/// counted.
#[tokio::test]
async fn the_versions_of_a_query_over_modified_at_are_ordered_by_the_clause() {
    let over = json!({"timeproperty": "modifiedAt"});
    let unobserved = |value: i64, day: u32| {
        let mut level = modified(property(value, 1), day);
        level.as_object_mut().expect("an instance").remove(&"https://uri.etsi.org/ngsi-ld/observedAt");
        level
    };
    let pages = vec![
        (vec![named(unobserved(2, 20), "x")], vec![vec![unobserved(5, 19)]]),
        (vec![], vec![vec![named(unobserved(1, 8), "x"), unobserved(6, 7)]]),
    ];
    assert_eq!(branch_after(&over, Some(3), pages).await, [(0, 2), (0, 5), (0, 6)]);
    let pages = vec![
        (vec![named(modified(property(1, 10), 20), "x")], vec![vec![modified(property(5, 9), 19)]]),
        (vec![], vec![vec![named(modified(property(2, 15), 8), "x"), modified(property(6, 5), 7)]]),
    ];
    assert_eq!(branch_after(&over, Some(2), pages).await, [(9, 5), (15, 2)]);
}
