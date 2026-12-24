//! What settling a retrieved evolution with a Snapshot's branch leaves to store.

use crate::staged_part::{SettledWithBranch, SoughtByMoment, SoughtScope, StagedInstance, StagedPart, StagedReading, name_unnamed, staged_event};
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    capture_mark::{CaptureMark, HolderSet},
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance, temporal_document::TemporalDocument},
};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use pretty_assertions::assert_eq;
use std::collections::{HashMap, HashSet};

fn speed() -> AttributeName {
    "https://example.com/speed".parse().expect("a valid attribute name")
}

fn scope() -> AttributeName {
    properties::SCOPE.as_str().parse().expect("a valid attribute name")
}

fn day(day: u32) -> DateTime<Utc> {
    format!("2024-01-{day:02}T00:00:00Z").parse::<NgsiLdDateTime>().expect("an instant").get()
}

fn identifier(name: &str) -> Identifier {
    format!("urn:i:{name}").parse().expect("an identifier")
}

/// The instance observed on `observed` and modified on `modified`, under `id`.
fn instance(id: Option<Identifier>, observed: u32, modified: Option<u32>) -> InstanceDocument {
    InstanceDocument::builder()
        .family(Some(AttributeType::Property))
        .observed_at(Some(Slot::Set(NgsiLdDateTime::normalise(day(observed)).expect("an instant"))))
        .modified_at(modified.map(|modified| SystemInstant::new(day(modified))))
        .instance_id(id)
        .build()
}

/// The evolution that holds `speeds` and `events` of the Scope.
fn evolution(speeds: Vec<InstanceDocument>, events: Vec<InstanceDocument>) -> TemporalDocument {
    let attributes = [(speed(), speeds), (scope(), events)]
        .into_iter()
        .filter(|(_, instances)| !instances.is_empty());
    let entity = EntityDocument::new(
        Some("urn:ngsi-ld:Vehicle:1".parse().expect("an identifier")),
        vec!["https://example.com/Vehicle".parse().expect("a type")],
        None,
        None,
        attributes.map(|(name, instances)| (name, AttributeMember::Instances(instances))).collect(),
    );
    TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
}

/// The branch that holds `speeds` and `events` of the Scope.
fn branch(mark: CaptureMark, speeds: Vec<InstanceDocument>, events: Vec<InstanceDocument>) -> StagedPart {
    let mut part = StagedPart::none(mark);
    part.attributes.insert(speed(), speeds);
    part.attributes.insert(scope(), events);
    part
}

/// The instances of `name` that `document` holds.
fn held(document: &TemporalDocument, name: &AttributeName) -> Vec<InstanceDocument> {
    let of_name = document.instances().filter(|(held, _)| *held == name);
    of_name.map(|(_, instance)| instance.clone()).collect()
}

/// Clause 4.5.5.3 orders two versions observed at one instant by `modifiedAt`,
/// whichever of them the branch holds.
#[test]
fn a_version_is_stored_only_where_it_is_more_current_than_the_one_held() {
    let version = |observed, modified| instance(Some(identifier("x")), observed, Some(modified));
    for (retrieved, stored) in [(version(1, 9), true), (version(1, 5), false), (version(1, 1), false), (version(2, 1), true)] {
        let mut document = evolution(vec![retrieved.clone(), instance(Some(identifier("y")), 3, Some(3))], Vec::new());
        let settled = branch(CaptureMark::draw(), vec![version(1, 5)], Vec::new()).settle(&mut document, |_, _| HolderSet::default());
        let mut expected = vec![instance(Some(identifier("y")), 3, Some(3))];
        if stored {
            expected.insert(0, retrieved.clone());
        }
        assert_eq!(held(&document, &speed()), expected, "{retrieved:?}");
        assert_eq!(settled.met, HashSet::from([identifier("x")]));
        assert_eq!(settled.replacing, stored.then(|| identifier("x")).into_iter().collect());
        assert_eq!(settled.renamed, []);
    }
}

/// An instance answered without an `instanceId` is told by what it holds. The
/// one stored under a minted name takes the name a holder has for it, and the
/// two names of two holders are two instances (clause 4.5.7).
#[test]
fn an_instance_restated_is_stored_once_under_the_name_a_holder_gave_it() {
    let mark = CaptureMark::draw();
    let minted = mark.mint(HolderSet::default());
    let minted_id = || minted.clone().into_identifier().expect("a minted identifier");
    let elsewhere = InstanceIdentity::generate().into_identifier().expect("a minted identifier");
    for (label, stored_as, retrieved, kept, renamed) in [
        ("neither named", minted_id(), instance(None, 1, Some(5)), vec![], vec![]),
        (
            "neither named, a later record",
            minted_id(),
            instance(None, 1, Some(9)),
            vec![instance(Some(minted_id()), 1, Some(9))],
            vec![],
        ),
        (
            "named now",
            minted_id(),
            instance(Some(identifier("x")), 1, Some(1)),
            vec![instance(Some(identifier("x")), 1, Some(5))],
            vec![minted.clone()],
        ),
        ("named before", identifier("x"), instance(None, 1, Some(1)), vec![], vec![]),
        ("named by another broker", elsewhere.clone(), instance(None, 1, Some(1)), vec![], vec![]),
        (
            "named apart",
            elsewhere,
            instance(Some(identifier("x")), 1, Some(5)),
            vec![instance(Some(identifier("x")), 1, Some(5))],
            vec![],
        ),
    ] {
        let mut document = evolution(vec![retrieved], Vec::new());
        let settled = branch(mark, vec![instance(Some(stored_as.clone()), 1, Some(5))], Vec::new()).settle(&mut document, |_, _| HolderSet::default());
        assert_eq!(held(&document, &speed()), kept, "{label}");
        assert_eq!(settled.renamed, renamed, "{label}");
        assert_eq!(settled.met.contains(&stored_as), label != "named apart", "{label}");
    }
}

/// Two instances alike that one holder has are two, so of two retrieved again
/// each is one of those the branch holds.
#[test]
fn two_alike_retrieved_again_are_the_two_the_branch_holds() {
    let mark = CaptureMark::draw();
    let minted = || Some(mark.mint(HolderSet::default()).into_identifier().expect("a minted identifier"));
    for (stored, retrieved, left) in [(2, 2, 0), (1, 2, 1), (2, 1, 0)] {
        let mut document = evolution(vec![instance(None, 1, None); retrieved], Vec::new());
        let part = branch(mark, (0..stored).map(|_| instance(minted(), 1, None)).collect(), Vec::new());
        assert_eq!(part.settle(&mut document, |_, _| HolderSet::default()).met.len(), stored.min(retrieved));
        assert_eq!(document.instance_count(), left, "{stored} held and {retrieved} retrieved");
    }
}

/// Clause 4.5.6 gives a Scope event no `instanceId`: one the branch holds is
/// left out whenever a holder recorded it, and another is stored beside it.
#[test]
fn a_scope_event_the_branch_holds_is_left_out() {
    let mut document = evolution(Vec::new(), vec![instance(None, 1, Some(9)), instance(None, 2, None)]);
    let settled = branch(CaptureMark::draw(), Vec::new(), vec![instance(None, 1, Some(1))]).settle(&mut document, |_, _| HolderSet::default());
    assert_eq!(held(&document, &scope()), [instance(None, 2, None)]);
    assert_eq!(settled, SettledWithBranch::default());
}

/// Only what may meet an instance of the branch is looked for there.
#[test]
fn an_instance_is_looked_for_by_what_can_tell_it() {
    let document = evolution(
        vec![instance(Some(identifier("x")), 1, None), instance(None, 2, None)],
        vec![instance(None, 3, None)],
    );
    let of = |days: &[u32]| HashMap::from([(speed(), days.iter().map(|on| (TimeProp::Observed, day(*on))).collect::<HashSet<_>>())]);
    for (by_moment, dated) in [
        (SoughtByMoment::None, HashMap::new()),
        (SoughtByMoment::Unnamed, of(&[2])),
        (SoughtByMoment::Every, of(&[1, 2])),
    ] {
        let reading = StagedReading {
            mark: CaptureMark::draw(),
            by_moment,
            scope: SoughtScope::Events,
        };
        let sought = reading.sought(&document);
        assert_eq!(sought.identities, [InstanceIdentity::from_identifier(identifier("x"))]);
        assert_eq!(sought.dated, dated, "{by_moment:?}");
    }
}

/// The part of the branch a query counted already is settled apart from the
/// others, and an unnamed instance is named before it is counted.
#[test]
fn the_part_split_off_is_the_one_named() {
    let named = |name: &str| instance(Some(identifier(name)), 1, None);
    let mut part = branch(CaptureMark::draw(), vec![named("x"), named("y")], vec![instance(None, 1, None)]);
    let split_off = part.split_off(|instance_id| *instance_id == identifier("y"));
    assert_eq!(split_off.attributes.get(&speed()), Some(&vec![named("y")]));
    assert_eq!(part.attributes.get(&speed()), Some(&vec![named("x")]));
    assert_eq!(part.attributes.get(&scope()).map(Vec::len), Some(1));

    let mark = CaptureMark::draw();
    let mut document = evolution(vec![named("x"), instance(None, 2, None)], vec![instance(None, 1, None)]);
    name_unnamed(&mut document, mark, |_, _| HolderSet::default()).expect("a minted identifier");
    let marked: Vec<bool> = held(&document, &speed())
        .iter()
        .filter_map(InstanceDocument::instance_id)
        .map(|instance_id| mark.is_of(&InstanceIdentity::from_identifier(instance_id.clone())))
        .collect();
    assert_eq!(marked, [false, true]);
    assert_eq!(held(&document, &scope()), [instance(None, 1, None)]);
}

/// The branch gives an instance answered without a time the instant it is
/// stored at, which says nothing of when a holder modified it.
#[test]
fn a_time_the_branch_gave_is_none_of_the_instance() {
    let row = |created: u32, modified: u32| TemporalHistoryRow {
        attribute_name: speed(),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        value: TemporalValue::Boolean { flag: true, datatype: None },
        observed_at: Some(day(1)),
        recorded_at: day(9),
        created_at: Some(day(created)),
        modified_at: Some(day(modified)),
        instance: EvolutionInstance::Attribute(InstanceIdentity::from_identifier(identifier("x"))),
        metadata: None,
        stream_extent: StreamExtent::Whole,
    };
    for (created, modified, times) in [(2, 3, (Some(2), Some(3))), (2, 9, (Some(2), None)), (9, 9, (None, None))] {
        let times = (times.0.map(day), times.1.map(day));
        let event = staged_event(row(created, modified)).expect("a readable row");
        assert_eq!((event.created_at().map(SystemInstant::get), event.modified_at().map(SystemInstant::get)), times);
        let version = StagedInstance::version(
            speed(),
            InstanceIdentity::from_identifier(identifier("x")),
            Some(day(1)),
            Some(day(modified)),
            day(9),
        );
        let StagedInstance { document, .. } = version.expect("a readable version");
        assert_eq!(
            (document.instant_on(TimeProp::Observed), document.modified_at().map(SystemInstant::get)),
            (Some(day(1)), times.1)
        );
    }
}

/// A holder answers the removal of a Scope without an `observedAt` where that is
/// its `deletedAt` (clauses 4.5.6 and 4.18), and the branch gives it that instant.
#[test]
fn a_scope_removal_is_read_as_its_holder_answered_it() {
    let removal = |observed: u32| TemporalHistoryRow {
        attribute_name: scope(),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        value: TemporalValue::Tombstone { deleted_at: day(4) },
        observed_at: Some(day(observed)),
        recorded_at: day(9),
        created_at: None,
        modified_at: None,
        instance: EvolutionInstance::Scope,
        metadata: None,
        stream_extent: StreamExtent::Whole,
    };
    for (observed, answered) in [(4, None), (3, Some(day(3)))] {
        let event = staged_event(removal(observed)).expect("a readable row");
        assert_eq!(event.instant_on(TimeProp::Observed), answered, "observed on day {observed}");
        assert_eq!(event.instant_on(TimeProp::Deleted), Some(day(4)));
    }
}
