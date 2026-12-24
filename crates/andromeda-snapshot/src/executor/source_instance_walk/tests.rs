use crate::executor::{
    instance_walk::WalkRefusal,
    source_instance_walk::{SourceInstanceWalk, refuse_unpositioned},
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_http_headers::ngsild_content_range::NgsiLdContentRange;
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    time::date_time::NgsiLdDateTime,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    registration::forwarding_mode::ForwardingMode,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use pretty_assertions::assert_eq;
use std::{num::NonZeroU32, slice};

const VEHICLE_1: &str = "urn:ngsi-ld:Vehicle:1";
const VEHICLE_2: &str = "urn:ngsi-ld:Vehicle:2";
const SOURCE_A: &str = "urn:ngsi-ld:ContextSourceRegistration:a";
const SOURCE_B: &str = "urn:ngsi-ld:ContextSourceRegistration:b";

fn at(day: u32) -> DateTime<Utc> {
    format!("2024-01-{day:02}T00:00:00Z").parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

fn speed() -> AttributeName {
    "https://example.com/speed".parse().expect("a valid attribute name")
}

fn brand() -> AttributeName {
    "https://example.com/brand".parse().expect("a valid attribute name")
}

fn scope() -> AttributeName {
    properties::SCOPE.as_str().parse().expect("a valid attribute name")
}

fn instance(day: u32) -> InstanceDocument {
    let observed = format!("2024-01-{day:02}T00:00:00Z");
    InstanceDocument::builder()
        .family(Some(AttributeType::Property))
        .observed_at(Some(Slot::Set(observed.parse::<NgsiLdDateTime>().expect("an instant"))))
        .build()
}

/// One entity as a source answers it: the instances of each attribute,
/// observed on the given days of January, and one Scope instance.
fn entity(id: &str, attributes: &[(AttributeName, &[u32])]) -> TemporalHistory {
    let mut members: IndexMap<AttributeName, AttributeMember> = attributes
        .iter()
        .map(|(name, days)| (name.clone(), AttributeMember::Instances(days.iter().map(|day| instance(*day)).collect())))
        .collect();
    members.insert(scope(), AttributeMember::Instances(vec![instance(1)]));
    let document = EntityDocument::new(
        Some(id.parse().expect("an identifier")),
        vec!["https://example.com/Vehicle".parse().expect("a type")],
        None,
        None,
        members,
    );
    TemporalHistory::Instances(TemporalDocument::new(document, EntitySystemTimes::default(), IndexMap::new()))
}

/// What one registration answered on one page.
struct Answer {
    /// The registration answering.
    registration: Identifier,
    /// The entities it answered.
    entities: Vec<TemporalHistory>,
    /// The instant its partial answer was cut at.
    cut: Option<DateTime<Utc>>,
}

/// What `registration` answered: `entities`, cut on day `cut` when it is
/// partial.
fn answer(registration: &str, entities: Vec<TemporalHistory>, cut: Option<u32>) -> Answer {
    Answer {
        registration: registration.parse().expect("a valid URI"),
        entities,
        cut: cut.map(at),
    }
}

/// A page cut short at the `Content-Range` `text`.
fn ranged(text: &str) -> PartialPage {
    PartialPage::Ranged(text.parse::<NgsiLdContentRange>().expect("a valid content range"))
}

/// What `registration` answered with `entities`, on pages cut short as
/// `partial_pages` says.
fn forwarded(registration: &str, entities: Vec<TemporalHistory>, partial_pages: Vec<PartialPage>) -> ForwardedTemporalEntities {
    ForwardedTemporalEntities {
        registration_id: Some(registration.parse().expect("a valid URI")),
        mode: ForwardingMode::Inclusive,
        entities,
        warnings: Vec::new(),
        linked_map: None,
        partial_pages,
    }
}

/// Trim every answer of one page, as the capture trims what the sources
/// answered.
fn trim(walk: &mut SourceInstanceWalk, answers: &mut [Answer]) {
    for answer in answers {
        walk.trim_answer(Some(&answer.registration), &mut answer.entities, answer.cut);
    }
}

/// One kept entity: its identifier, the days of every attribute but the
/// Scope, and how many Scope instances.
type Kept = (String, Vec<(String, Vec<u32>)>, usize);

/// What each kept entity holds.
fn kept(answers: &[Answer]) -> Vec<Kept> {
    answers
        .iter()
        .flat_map(|answer| &answer.entities)
        .filter_map(|history| match history {
            TemporalHistory::Instances(document) => Some(document),
            TemporalHistory::Aggregates(_) => None,
        })
        .map(|document| {
            let attributes = document
                .entity()
                .attributes()
                .iter()
                .filter(|(name, member)| **name != scope() && !member.instances().is_empty())
                .map(|(name, member)| {
                    let days = member
                        .instances()
                        .iter()
                        .filter_map(|instance| instance.instant_on(TimeProp::Observed))
                        .filter_map(|instant| u32::try_from((instant - at(1)).num_days() + 1).ok())
                        .collect();
                    (name.to_string(), days)
                })
                .collect();
            let scopes = document.instances().filter(|(name, _)| **name == scope()).count();
            (document.id().map_or_default(ToString::to_string), attributes, scopes)
        })
        .collect()
}

fn walk() -> SourceInstanceWalk {
    SourceInstanceWalk::new(TimeInterval::After(at(1)), TimeProp::Observed, None)
}

/// Clause 4.18: a source answers the Scopes of the window it is asked over, so
/// those of an entity it first answers over the rest of it are a part. One it
/// answered before, on the same pass or an earlier one, came with all of them, and
/// a source that is asked no further isn't asked for them either.
#[test]
fn an_entity_first_answered_over_the_rest_of_the_window_was_met_late() {
    let first = || entity(VEHICLE_1, &[(speed(), &[2])]);
    let second = || entity(VEHICLE_2, &[(speed(), &[4])]);
    let mut walk = walk();
    trim(
        &mut walk,
        &mut [
            answer(SOURCE_A, vec![first()], Some(2)),
            answer(SOURCE_B, vec![entity(VEHICLE_1, &[(speed(), &[2])]), second()], Some(2)),
        ],
    );
    assert_eq!(walk.met_late().count(), 0);
    walk.next_pass().expect("a cut to read on from");
    trim(
        &mut walk,
        &mut [
            answer(SOURCE_A, vec![second()], None),
            answer(SOURCE_A, vec![second()], None),
            answer(SOURCE_B, vec![second()], None),
        ],
    );
    let registration: Identifier = SOURCE_A.parse().expect("a valid URI");
    let late: Vec<Identifier> = vec![VEHICLE_2.parse().expect("an identifier")];
    assert_eq!(walk.met_late().collect::<Vec<_>>(), vec![(&registration, late)]);
    walk.stop_asking(vec![registration]);
    assert_eq!(walk.met_late().count(), 0);
}

/// A source read to the end of the window apart is asked no further, and the walk
/// that read it says which entities it answered over the rest of the window alone.
#[test]
fn a_walk_takes_over_what_another_read_to_the_end() {
    let (first, second) = (entity(VEHICLE_1, &[(speed(), &[2])]), entity(VEHICLE_2, &[(speed(), &[4])]));
    let mut read_out = walk();
    trim(&mut read_out, &mut [answer(SOURCE_A, vec![first], Some(2))]);
    read_out.next_pass().expect("a cut to read on from");
    trim(&mut read_out, &mut [answer(SOURCE_A, vec![second], None)]);
    let registration: Identifier = SOURCE_A.parse().expect("a valid URI");
    let mut walk = walk();

    walk.take_over(slice::from_ref(&registration), read_out);

    assert_eq!(walk.stopped(), slice::from_ref(&registration));
    let late: Vec<Identifier> = vec![VEHICLE_2.parse().expect("an identifier")];
    assert_eq!(walk.met_late().collect::<Vec<_>>(), vec![(&registration, late)]);
    assert_eq!(walk.next_pass(), Ok(None));
}

/// Clauses 5.16.1.4 and 6.3.10: a source answer cut twice is read to the end
/// of the window in resumed passes, each opening at the previous cut, and
/// every instance and the Scope are kept once.
#[test]
fn a_source_answer_cut_twice_is_read_to_the_end_in_resumed_passes() {
    let mut walk = walk();
    let passes = [
        (vec![1, 2], Some(2), Some(TimeInterval::After(at(2)))),
        (vec![2, 3], Some(3), Some(TimeInterval::After(at(3)))),
        (vec![3, 4], None, None),
    ];
    let mut stored = Vec::new();
    for (days, cut, next) in passes {
        let mut answers = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &days)])], cut)];
        trim(&mut walk, &mut answers);
        stored.extend(kept(&answers));
        assert_eq!(walk.next_pass(), Ok(next));
    }
    let speed = speed().to_string();
    assert_eq!(
        stored,
        vec![
            (VEHICLE_1.to_owned(), vec![(speed.clone(), vec![1, 2])], 1),
            (VEHICLE_1.to_owned(), vec![(speed.clone(), vec![3])], 0),
            (VEHICLE_1.to_owned(), vec![(speed, vec![4])], 0),
        ]
    );
}

/// An entity of the source's page that a partial answer left out, its every
/// instance past the cut, is kept whole on the resumed pass, its Scope with it.
#[test]
fn an_entity_a_partial_answer_left_out_is_kept_whole_on_the_resumed_pass() {
    let mut walk = walk();
    let mut first = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1])])], Some(1))];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::After(at(1)))));
    let mut resumed = vec![answer(
        SOURCE_A,
        vec![entity(VEHICLE_1, &[(speed(), &[1, 2])]), entity(VEHICLE_2, &[(speed(), &[3])])],
        None,
    )];
    trim(&mut walk, &mut resumed);
    let speed = speed().to_string();
    assert_eq!(
        kept(&resumed),
        vec![
            (VEHICLE_1.to_owned(), vec![(speed.clone(), vec![2])], 0),
            (VEHICLE_2.to_owned(), vec![(speed, vec![3])], 1),
        ]
    );
}

/// The resumed pass opens at the earliest cut of every source, and what each
/// registration kept of one entity is its own: the source cut later keeps
/// only what lies past its own cut.
#[test]
fn a_resumed_pass_opens_at_the_least_cut_and_keeps_what_each_source_already_answered() {
    let mut walk = walk();
    let mut first = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 2, 3])])], Some(3)),
        answer(SOURCE_B, vec![entity(VEHICLE_1, &[(brand(), &[1])])], Some(1)),
    ];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::After(at(1)))));
    let mut resumed = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 2, 3, 4])])], None),
        answer(SOURCE_B, vec![entity(VEHICLE_1, &[(brand(), &[1, 2])])], None),
    ];
    trim(&mut walk, &mut resumed);
    assert_eq!(
        kept(&resumed),
        vec![
            (VEHICLE_1.to_owned(), vec![(speed().to_string(), vec![4])], 0),
            (VEHICLE_1.to_owned(), vec![(brand().to_string(), vec![2])], 0),
        ]
    );
    assert_eq!(walk.next_pass(), Ok(None));
}

/// An entity a complete answer held is not kept again when a resumed pass,
/// opened for another source's cut, answers it again.
#[test]
fn an_entity_a_complete_answer_held_is_not_kept_again_on_a_resumed_pass() {
    let mut walk = walk();
    let mut first = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 2])])], None),
        answer(SOURCE_B, vec![entity(VEHICLE_2, &[(speed(), &[1])])], Some(1)),
    ];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::After(at(1)))));
    let mut resumed = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 2])])], None),
        answer(SOURCE_B, vec![entity(VEHICLE_2, &[(speed(), &[1, 2])])], None),
    ];
    trim(&mut walk, &mut resumed);
    assert_eq!(kept(&resumed), vec![(VEHICLE_2.to_owned(), vec![(speed().to_string(), vec![2])], 0)]);
}

/// A `between` window resumes up to its closing instant.
#[test]
fn a_between_window_resumes_up_to_its_closing_instant() {
    let mut walk = SourceInstanceWalk::new(TimeInterval::Between { from: at(1), to: at(20) }, TimeProp::Observed, None);
    let mut answers = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 5])])], Some(5))];
    trim(&mut walk, &mut answers);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::Between { from: at(5), to: at(20) })));
}

/// A pass cut where the previous one was cut cannot be read past.
#[test]
fn a_pass_cut_no_later_than_the_previous_one_stalls_the_walk() {
    let mut walk = walk();
    let mut first = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2])])], Some(2))];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::After(at(2)))));
    let mut resumed = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2])])], Some(2))];
    trim(&mut walk, &mut resumed);
    assert_eq!(walk.next_pass(), Err(WalkRefusal::Stalled { at: at(2) }));
}

fn backward(last_n: u32) -> SourceInstanceWalk {
    SourceInstanceWalk::new(TimeInterval::After(at(1)), TimeProp::Observed, NonZeroU32::new(last_n))
}

/// Clauses 5.16.1.4 and 6.3.10: a source answer to a `lastN` above its
/// maximum, cut backwards twice, is read in passes each over the window ending
/// at the previous cut, and the stream keeps only the instances it lacks to
/// reach `lastN`.
#[test]
fn a_backward_source_answer_is_read_in_passes_ending_at_its_cut() {
    let mut walk = backward(3);
    let passes = [
        (vec![8, 9], Some(8), Some(TimeInterval::Between { from: at(1), to: at(8) })),
        (vec![5, 6, 7], Some(5), Some(TimeInterval::Between { from: at(1), to: at(5) })),
        (vec![3, 4], None, None),
    ];
    let mut stored = Vec::new();
    for (days, cut, next) in passes {
        let mut answers = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &days)])], cut)];
        trim(&mut walk, &mut answers);
        stored.push(kept(&answers));
        assert_eq!(walk.next_pass(), Ok(next));
    }
    let speed = speed().to_string();
    assert_eq!(
        stored,
        vec![
            vec![(VEHICLE_1.to_owned(), vec![(speed.clone(), vec![8, 9])], 1)],
            vec![(VEHICLE_1.to_owned(), vec![(speed, vec![7])], 0)],
            vec![],
        ]
    );
}

/// A backward pass resumes before the latest cut of the previous one, and
/// each registration keeps only what lies before its own cut, up to what its
/// streams lack of `lastN`.
#[test]
fn a_backward_pass_ends_at_the_latest_cut_and_keeps_what_each_source_lacks() {
    let mut walk = backward(5);
    let mut first = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[6, 7, 8])])], Some(6)),
        answer(SOURCE_B, vec![entity(VEHICLE_1, &[(brand(), &[3, 4, 5])])], Some(3)),
    ];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::Between { from: at(1), to: at(6) })));
    let mut resumed = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[3, 4, 5])])], None),
        answer(SOURCE_B, vec![entity(VEHICLE_1, &[(brand(), &[1, 2, 3, 4, 5])])], None),
    ];
    trim(&mut walk, &mut resumed);
    assert_eq!(
        kept(&resumed),
        vec![
            (VEHICLE_1.to_owned(), vec![(speed().to_string(), vec![4, 5])], 0),
            (VEHICLE_1.to_owned(), vec![(brand().to_string(), vec![1, 2])], 0),
        ]
    );
    assert_eq!(walk.next_pass(), Ok(None));
}

/// Clause 6.3.10 ends a backward range at the least recent instant of its
/// page, so of an answer cut on two pages the walk resumes before the later
/// end, which both pages reached.
#[test]
fn a_backward_answer_cut_on_two_pages_resumes_before_the_later_range_end() {
    let mut walk = backward(5);
    let mut answers = [forwarded(
        SOURCE_A,
        vec![entity(VEHICLE_1, &[(speed(), &[6, 7])]), entity(VEHICLE_2, &[(speed(), &[4, 5])])],
        vec![
            ranged("DateTime 2024-01-07T00:00:00Z-2024-01-06T00:00:00Z/5"),
            ranged("DateTime 2024-01-05T00:00:00Z-2024-01-04T00:00:00Z/5"),
        ],
    )];
    walk.trim(&mut answers);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::Between { from: at(1), to: at(6) })));
}

/// A backward pass cut no earlier than the instant it resumed at cannot be
/// read past, as a stalled forward pass cannot.
#[test]
fn a_backward_pass_cut_no_earlier_than_the_previous_one_stalls_the_walk() {
    let mut walk = backward(5);
    let mut first = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[5, 6])])], Some(5))];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::Between { from: at(1), to: at(5) })));
    let mut resumed = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[5])])], Some(5))];
    trim(&mut walk, &mut resumed);
    assert_eq!(walk.next_pass(), Err(WalkRefusal::Stalled { at: at(5) }));
}

/// Clauses 5.16.1.4 and 6.3.10: a source page cut short at no readable range
/// names no instant the rest can be asked from, so the capture cannot retrieve
/// every page, beside a source that answered in full.
#[test]
fn a_source_answer_cut_short_at_no_range_is_refused() {
    let answers = [
        forwarded(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1])])], Vec::new()),
        forwarded(SOURCE_B, vec![entity(VEHICLE_2, &[(speed(), &[1])])], vec![PartialPage::Unranged]),
    ];
    assert_eq!(refuse_unpositioned(&answers), Err(WalkRefusal::Unpositioned));
}

/// A source page cut short at no readable range on a pass resumed past a
/// ranged cut is refused as on the first pass.
#[test]
fn a_source_answer_cut_short_at_no_range_on_a_resumed_pass_is_refused() {
    let mut walk = walk();
    let mut first = vec![answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[1, 2])])], Some(2))];
    trim(&mut walk, &mut first);
    assert_eq!(walk.next_pass(), Ok(Some(TimeInterval::After(at(2)))));
    let mut whole = [forwarded(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2, 3])])], Vec::new())];
    assert_eq!(refuse_unpositioned(&whole), Ok(()));
    walk.trim(&mut whole);
    let resumed = [forwarded(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[3, 4])])], vec![PartialPage::Unranged])];
    assert_eq!(refuse_unpositioned(&resumed), Err(WalkRefusal::Unpositioned));
}
