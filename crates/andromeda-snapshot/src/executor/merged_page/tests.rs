use crate::executor::{
    branch_histories::BranchHistories,
    capture_progress::CaptureProgress,
    history_fixture::{answer, identifier, recorded},
    materialized_entities::MaterializedEntities,
    merged_last_n::MergedLastN,
    merged_page::PageParts,
    page_fixture::{LEVEL, instance, level, modified, named, property, query, reduced, whole_pass},
    source_pass::SourcePass,
    split_verdict::SplitVerdict,
    temporal_double::{BranchInstances, holding, judging},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::temporal::{
    temporal_document::{TemporalDocument, held_versions::HeldVersions},
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::{
    split_filter::LeafTruths,
    temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        emptied_entity::EmptiedEntity,
    },
};
use andromeda_temporal::{local_in_effect::LocalInEffect, query_reading::QueryReading, split_settlement::AnsweredParts};
use chrono::{Datelike, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{JsonValueMutTrait, Value, json};
use std::sync::{Arc, Mutex};

const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";
const ZONE: &str = "https://example.com/zone";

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
        emptied: EmptiedEntity::LeftOut,
        versions: None,
    };
    let mut progress = CaptureProgress::after(BranchHistories::beside(MaterializedEntities::default(), Utc::now()));
    progress.last_n = params.last_n.map(|last_n| MergedLastN::new(last_n, params.timeproperty_or_default()));
    let pass = whole_pass(&params, &verdict);
    let settled = reduced(&temporal, pass, parts, progress.others(pass)).await;
    settled.into_iter().map(|settled| settled.document).collect()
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

/// Clauses 4.5.5.3 and 5.7.4.4: of the level 1 a source has in the named dataset and
/// this broker, in a later version, in another, the merged entity holds the latter, so
/// the Snapshot holds the entity without a level, as the query answers it.
#[tokio::test]
async fn an_instance_held_here_in_a_later_version_of_another_dataset_is_not_stored() {
    let temporal = judging([]);
    let params = query(&temporal, &json!({"datasetId": ["urn:ngsi-ld:Dataset:a"]}), None);
    let in_dataset = |mut level: Value| {
        level["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": "urn:ngsi-ld:Dataset:a"}]);
        recorded(1, &json!({LEVEL: [level]}))
    };
    let later = recorded(1, &json!({LEVEL: [named(property(2, 9), "x")]}));
    let mut versions = HeldVersions::default();
    for (name, instance) in later.instances() {
        versions.add(&identifier(1), name, instance);
    }
    let verdict = SplitVerdict::default();
    let pass = whole_pass(&params, &verdict);
    for (level, stored) in [(named(property(1, 8), "x"), vec![]), (named(property(1, 8), "y"), vec![8])] {
        let parts = PageParts {
            held_here: vec![TemporalHistory::Instances(recorded(1, &json!({})))],
            answered: vec![answer(vec![in_dataset(level)])],
            emptied: EmptiedEntity::Answered,
            versions: Some(&versions),
        };
        let mut progress = CaptureProgress::after(BranchHistories::beside(MaterializedEntities::default(), Utc::now()));
        let settled = reduced(&temporal, pass, parts, progress.others(pass)).await;
        let documents: Vec<Vec<u32>> = settled.iter().map(|settled| days(&settled.document, LEVEL)).collect();
        assert_eq!(documents, [stored]);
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
    let branch = Arc::new(Mutex::new(BranchInstances::default()));
    let temporal = holding(Arc::clone(&branch));
    let params = query(&temporal, members, last_n);
    let mut progress = CaptureProgress::after(BranchHistories::beside(MaterializedEntities::default(), Utc::now()));
    progress.last_n = params.last_n.map(|last_n| MergedLastN::new(last_n, params.timeproperty_or_default()));
    let verdict = SplitVerdict::default();
    let pass = whole_pass(&params, &verdict);
    for (held_here, answered) in pages {
        let part = |levels: Vec<Value>| (!levels.is_empty()).then(|| recorded(1, &json!({LEVEL: levels})));
        let answered: Vec<ForwardedTemporalEntities> = answered.into_iter().filter_map(part).map(|levels| answer(vec![levels])).collect();
        progress.gather(SourcePass::answering(answered, 10));
        let parts = PageParts {
            held_here: part(held_here).map(TemporalHistory::Instances).into_iter().collect(),
            answered: progress.parts.take(&[identifier(1)], pass.settled),
            emptied: EmptiedEntity::LeftOut,
            versions: None,
        };
        for settled in reduced(&temporal, pass, parts, progress.others(pass)).await {
            progress.captured.extend(settled.document.id().cloned());
            branch.lock().expect("an unpoisoned lock").store(&settled, progress.histories.mark());
        }
    }
    let branch = branch.lock().expect("an unpoisoned lock");
    let mut levels: Vec<(u32, i64)> = branch.of(&identifier(1)).map(|(_, instance)| level(instance)).collect();
    levels.sort_unstable();
    levels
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
    let branch = Arc::new(Mutex::new(BranchInstances::default()));
    let temporal = holding(Arc::clone(&branch));
    let params = query(&temporal, &json!({"timeproperty": "modifiedAt"}), None);
    let verdict = SplitVerdict::default();
    let pass = whole_pass(&params, &verdict);
    let mut progress = CaptureProgress::after(BranchHistories::beside(MaterializedEntities::default(), Utc::now()));
    let mut stored = Vec::new();
    for (value, day) in [(2, 20), (1, 11)] {
        let level = recorded(1, &json!({LEVEL: [named(modified(property(value, day), day), "x")]}));
        progress.gather(SourcePass::answering(vec![answer(vec![level])], 10));
        let parts = PageParts {
            held_here: Vec::new(),
            answered: progress.parts.take(&[identifier(1)], pass.settled),
            emptied: EmptiedEntity::LeftOut,
            versions: None,
        };
        let settled = reduced(&temporal, pass, parts, progress.others(pass)).await;
        for settled in &settled {
            progress.captured.extend(settled.document.id().cloned());
            branch.lock().expect("an unpoisoned lock").store(settled, progress.histories.mark());
        }
        stored.push(settled.len());
    }
    assert_eq!(stored, [1, 0]);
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
