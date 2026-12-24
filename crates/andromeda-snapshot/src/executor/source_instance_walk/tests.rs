use crate::executor::{
    instance_walk::WalkRefusal,
    source_instance_walk::{SourceInstanceWalk, refuse_unpositioned},
};
use andromeda_federation::{incomplete_answer::FRUITLESS_PARTS, outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_http_headers::ngsild_content_range::NgsiLdContentRange;
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    time::{date_time::NgsiLdDateTime, rendering::instant_text},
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
use std::{mem, num::NonZeroU32, slice};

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
    observed(&format!("2024-01-{day:02}T00:00:00Z"))
}

/// An instance observed at `observed`.
fn observed(observed: &str) -> InstanceDocument {
    InstanceDocument::builder()
        .family(Some(AttributeType::Property))
        .observed_at(Some(Slot::Set(observed.parse::<NgsiLdDateTime>().expect("an instant"))))
        .build()
}

/// One entity as a source answers it: the instances of each attribute,
/// observed on the given days of January, and one Scope instance.
fn entity(id: &str, attributes: &[(AttributeName, &[u32])]) -> TemporalHistory {
    let members = attributes
        .iter()
        .map(|(name, days)| (name.clone(), days.iter().map(|day| instance(*day)).collect()));
    holding(id, members)
}

/// The entity `id` with the instances of each attribute, and one Scope instance.
fn holding(id: &str, attributes: impl IntoIterator<Item = (AttributeName, Vec<InstanceDocument>)>) -> TemporalHistory {
    let mut members: IndexMap<AttributeName, AttributeMember> = attributes
        .into_iter()
        .map(|(name, instances)| (name, AttributeMember::Instances(instances)))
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
    let mut forwarded: Vec<ForwardedTemporalEntities> = answers
        .iter_mut()
        .map(|answer| {
            let partial_pages = answer.cut.map(|cut| ranged(&format!("DateTime 2024-01-01T00:00:00Z-{}/*", instant_text(cut))));
            forwarded(
                answer.registration.as_str(),
                mem::take(&mut answer.entities),
                partial_pages.into_iter().collect(),
            )
        })
        .collect();
    walk.trim(&mut forwarded);
    for (answer, forwarded) in answers.iter_mut().zip(forwarded) {
        answer.entities = forwarded.entities;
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
    assert_eq!(walk.next_pass(), None);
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
        assert_eq!(walk.next_pass(), next);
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(1))));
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(1))));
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
    assert_eq!(walk.next_pass(), None);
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(1))));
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::Between { from: at(5), to: at(20) }));
}

/// What a source answers to each pass in turn, and what comes of it: how many passes
/// it is asked for, and the warning it is given in the end, if any.
fn asked_until_it_ends(mut walk: SourceInstanceWalk, answer: impl Fn(u32) -> (Vec<TemporalHistory>, Option<PartialPage>)) -> (u32, Option<String>) {
    let registration: Identifier = SOURCE_A.parse().expect("a valid URI");
    for pass in 1..=1_000 {
        let (entities, cut) = answer(pass);
        let mut answers = [forwarded(SOURCE_A, entities, cut.into_iter().collect())];
        walk.trim(&mut answers);
        let warning = answers[0].warnings.first().map(ToString::to_string);
        assert_eq!(walk.stopped().contains(&registration), warning.is_some());
        if walk.next_pass().is_none() {
            return (pass, warning);
        }
    }
    panic!("the source is asked without end");
}

/// Clauses 5.16.1.4 and 6.3.10: a pass is followed by another only while a source
/// answers something new or its cut moves on, the latter a number of times. A source
/// that ends otherwise is named, whether it holds one entity, two or none, and
/// whether its cut stands still or moves on with the time of the answer.
#[test]
fn a_source_that_leads_no_further_is_asked_a_bounded_number_of_times_and_named() {
    let cut_at = |second: u32| {
        Some(ranged(&format!(
            "DateTime 2024-01-01T00:00:00Z-2024-01-09T00:{:02}:{:02}Z/*",
            second / 60,
            second % 60
        )))
    };
    let vehicles = |count: usize| -> Vec<TemporalHistory> {
        [VEHICLE_1, VEHICLE_2]
            .into_iter()
            .take(count)
            .map(|vehicle| entity(vehicle, &[(speed(), &[8])]))
            .collect()
    };
    let named = |reason: &str| Some(format!("111 - \"context source {SOURCE_A} {reason}; its answer is incomplete\""));
    let repeated = named("answered a page it already answered instead of the next one");
    let stands_still = named("cut its history short at an instant it cannot be resumed past");
    let without_end = named("answered parts of its history without a new instance that still stop short");
    for count in [1, 2] {
        assert_eq!(
            asked_until_it_ends(walk(), |_| (vehicles(count), cut_at(1))),
            (2, repeated.clone()),
            "{count}, the cut stands still"
        );
        assert_eq!(
            asked_until_it_ends(walk(), |pass| (vehicles(count), cut_at(pass))),
            (2, repeated.clone()),
            "{count}, the cut moves on"
        );
    }
    assert_eq!(asked_until_it_ends(walk(), |_| (Vec::new(), cut_at(1))), (2, stands_still));
    assert_eq!(
        asked_until_it_ends(walk(), |pass| (Vec::new(), cut_at(pass))),
        (FRUITLESS_PARTS + 1, without_end)
    );
}

/// Clause 6.3.10: a source has more of the window while its last answer was cut short.
#[test]
fn a_source_has_said_that_it_holds_more_while_its_answer_is_cut_short() {
    let mut walk = walk();
    let promising = |walk: &SourceInstanceWalk| walk.cut_short().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(promising(&walk), Vec::<String>::new());
    let mut first = vec![
        answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2])])], Some(2)),
        answer(SOURCE_B, vec![entity(VEHICLE_2, &[(speed(), &[1])])], None),
    ];
    trim(&mut walk, &mut first);
    assert_eq!(promising(&walk), [SOURCE_A]);
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(2))));
    trim(&mut walk, &mut [answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2, 3])])], None)]);
    assert_eq!(promising(&walk), Vec::<String>::new());
}

/// A source that answers a stretch of time after another goes on past a gap in what
/// it holds, and one that ends is no failure.
#[test]
fn a_source_with_a_gap_in_its_history_is_read_past_it() {
    let hour = |hour: u32| format!("2024-01-{:02}T{:02}:00:00Z", 2 + hour / 24, hour % 24);
    let answer = |pass: u32| {
        let entities = match pass {
            1 => vec![entity(VEHICLE_1, &[(speed(), &[1])])],
            90 => vec![entity(VEHICLE_1, &[(speed(), &[6])])],
            _ => Vec::new(),
        };
        let cut = (pass < 150).then(|| ranged(&format!("DateTime 2024-01-01T00:00:00Z-{}/*", hour(pass))));
        (entities, cut)
    };
    assert_eq!(asked_until_it_ends(walk(), answer), (150, None));
}

/// A source asked again from the cut of another one answers what it had answered,
/// which says nothing against it.
#[test]
fn a_source_that_waits_for_another_one_is_not_named() {
    let mut walk = walk();
    for pass in 1..=200 {
        let slow = ranged(&format!("DateTime 2024-01-01T00:00:00Z-2024-01-03T{:02}:{:02}:00Z/*", pass / 60, pass % 60));
        let mut answers = [
            forwarded(
                SOURCE_A,
                vec![holding(
                    VEHICLE_1,
                    [(speed(), vec![observed(&format!("2024-01-03T{:02}:{:02}:00Z", pass / 60, pass % 60))])],
                )],
                vec![slow],
            ),
            forwarded(
                SOURCE_B,
                vec![entity(VEHICLE_2, &[(speed(), &[8])])],
                vec![ranged("DateTime 2024-01-01T00:00:00Z-2024-01-09T00:00:00Z/*")],
            ),
        ];
        walk.trim(&mut answers);
        assert!(walk.next_pass().is_some());
        assert_eq!(walk.stopped(), [], "{pass}");
    }
}

/// A source that repeats itself is asked no further, so its cut holds back neither
/// the window the others are asked over nor what a pass stores.
#[test]
fn the_cut_of_a_source_that_repeats_itself_bounds_no_pass() {
    let mut walk = walk();
    walk.stop_asking(vec![SOURCE_A.parse().expect("a valid URI")]);
    trim(
        &mut walk,
        &mut [
            answer(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2])])], Some(2)),
            answer(SOURCE_B, vec![entity(VEHICLE_1, &[(speed(), &[2, 4])])], Some(4)),
        ],
    );
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(4))));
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
        assert_eq!(walk.next_pass(), next);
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::Between { from: at(1), to: at(6) }));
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
    assert_eq!(walk.next_pass(), None);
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::Between { from: at(1), to: at(6) }));
}

/// A backward pass cut no earlier than the instant it resumed at leads no further, as
/// a forward pass that stands still doesn't.
#[test]
fn a_backward_pass_cut_no_earlier_than_the_previous_one_ends_the_walk() {
    let cut = || Some(ranged("DateTime 2024-01-09T00:00:00Z-2024-01-05T00:00:00Z/5"));
    for days in [&[5, 6][..], &[5], &[]] {
        let entities = || (!days.is_empty()).then(|| entity(VEHICLE_1, &[(speed(), days)])).into_iter().collect();
        let (passes, warning) = asked_until_it_ends(backward(5), |_| (entities(), cut()));
        assert_eq!((passes, warning.is_some()), (2, true), "{days:?}");
    }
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
    assert_eq!(walk.next_pass(), Some(TimeInterval::After(at(2))));
    let mut whole = [forwarded(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[2, 3])])], Vec::new())];
    assert_eq!(refuse_unpositioned(&whole), Ok(()));
    walk.trim(&mut whole);
    let resumed = [forwarded(SOURCE_A, vec![entity(VEHICLE_1, &[(speed(), &[3, 4])])], vec![PartialPage::Unranged])];
    assert_eq!(refuse_unpositioned(&resumed), Err(WalkRefusal::Unpositioned));
}
