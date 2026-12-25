//! Clauses 4.3.6.7 and 5.12: one request names the types of every Entity it asks for,
//! so a source answers an Entity by the types of the others too. What it answered is
//! remembered. It counts once a Relationship declares the Entity of such a type, no
//! source is asked for it again, and until then it counts for nothing.

use crate::{
    port::{split_page::SplitPage, split_target::SplitTarget},
    query::{
        decided_filter_fixture::DecidedBy,
        expanded_fixture::{link, named, part, property, two_that_change_types},
        hop_tenant_test_double::{SentRequest, Source, Sources, Store, Tenant, block, block_of_attributes, compiled, received},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{outcome::ForwardedEntities, split_entities::SplitEntities};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode};
use andromeda_ngsi_ld_query::{
    filter::reading::source_held_targets::TargetHolders,
    projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
};
use iri_rs::IriBuf;
use sonic_rs::json;
use std::{num::NonZeroU32, sync::Arc};

/// The Sensors `tenant` answers the filter `q` with, decided as `by` says.
async fn selected(tenant: &Tenant, q: &str, by: DecidedBy) -> Vec<String> {
    by.answered(tenant, q, &compiled(&named(q))).await.expect("the filter is decided")
}

/// The filter that follows both Relationships of the Sensor, and then what each Room
/// declares of itself.
const THROUGH_THE_WINGS: &str = "room{wing{humidity}}>50|floor{wing{humidity}}>50";

/// The request a source is sent for the entities `ids` of the types `kinds`.
fn sent(source: usize, ids: &[&str], kinds: &[&str]) -> SentRequest {
    SentRequest {
        source,
        ids: ids.iter().map(ToString::to_string).collect(),
        types: kinds.iter().map(|kind| format!("https://example.com/{kind}")).collect(),
    }
}

/// A source that holds neither Room answered for both types, in one request where one
/// block registers both, and else in one for each type, which names the Room of the
/// other one too. The hop after declares each Room of the other type, which it answered
/// for.
#[tokio::test]
async fn a_source_is_not_sent_a_request_it_has_answered() {
    let both = ["urn:r:1", "urn:r:2"];
    for by in DecidedBy::ALL {
        for (source, requests) in [
            (Source::of_each(&["Room", "Hall"], Vec::new()), vec![sent(0, &both, &["Hall", "Room"])]),
            (by_two_blocks(Vec::new()), vec![sent(0, &both, &["Room"]), sent(0, &both, &["Hall"])]),
        ] {
            let tenant = two_that_change_types(vec![source]);
            pretty_assertions::assert_eq!(selected(&tenant, THROUGH_THE_WINGS, by).await, Vec::<String>::new());
            pretty_assertions::assert_eq!(tenant.sent_in_order(), requests, "{by:?}");
        }
    }
}

/// A source with one block for Rooms and one for Halls, holding `entities`.
fn by_two_blocks(entities: Vec<EntityState>) -> Source {
    Source {
        blocks: vec![block("Room"), block("Hall")],
        ..Source::of_rooms(entities)
    }
}

/// The source holds Room 1 as a Hall. It answers so where Room 2 is asked for as one,
/// and the hop after declares Room 1 one too. The part is one of Room 1 then, whether
/// or not the source would answer once more.
#[tokio::test]
async fn a_part_a_source_answered_stays_when_it_is_asked_again_and_fails() {
    let hall = || vec![part("urn:r:1", "Hall", &[("humidity", property(60))])];
    for silent in [Vec::new(), vec![2]] {
        for by in DecidedBy::ALL {
            for (source, requests) in [(Source::of_each(&["Room", "Hall"], hall()), 1), (by_two_blocks(hall()), 2)] {
                let silent = silent.clone();
                let tenant = two_that_change_types(vec![Source { silent, ..source }]);
                pretty_assertions::assert_eq!(selected(&tenant, THROUGH_THE_WINGS, by).await, ["urn:s:1"], "{by:?}");
                pretty_assertions::assert_eq!(tenant.sent().len(), requests, "{by:?}");
            }
        }
    }
}

/// A source answers for Room 1 by the type of Room 2. As long as nobody declares Room
/// 1 a Hall, it is what it would be if it were asked for alone, for the hops that read
/// it and for those that go on from it.
#[tokio::test]
async fn a_part_of_a_type_nobody_declares_is_no_part_of_the_entity() {
    let tenant = || {
        let hall = part("urn:r:1", "Hall", &[("humidity", property(60)), ("far", link("urn:r:3", "Hall"))]);
        let far = part("urn:r:3", "Hall", &[("level", property(9))]);
        let entities = vec![
            part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Room")), ("floor", link("urn:r:2", "Hall"))]),
            part("urn:r:1", "Room", &[("temperature", property(20))]),
        ];
        Tenant::of(
            Store { entities, ..Store::default() },
            Sources::from(vec![Source::of_each(&["Room", "Hall"], vec![hall, far])]),
        )
    };
    for by in DecidedBy::ALL {
        for (q, holds) in [
            ("room{humidity}>50|floor{level}>5", false),
            ("room{far{level}}>5|floor{level}>5", false),
            ("room{temperature}<30|floor{level}>5", true),
        ] {
            let expected: &[&str] = if holds { &["urn:s:1"] } else { &[] };
            pretty_assertions::assert_eq!(selected(&tenant(), q, by).await, expected, "{q} by {by:?}");
        }
    }
}

/// A source that did not answer said nothing of either Room. Each is asked of it again
/// once a further type leads to it, by all its types.
#[tokio::test]
async fn a_source_that_did_not_answer_is_asked_again_by_a_further_type() {
    for by in DecidedBy::ALL {
        let hall = part("urn:r:1", "Hall", &[("humidity", property(60))]);
        let tenant = two_that_change_types(vec![Source {
            silent: vec![1],
            ..Source::of_each(&["Room", "Hall"], vec![hall])
        }]);
        pretty_assertions::assert_eq!(selected(&tenant, THROUGH_THE_WINGS, by).await, ["urn:s:1"], "{by:?}");
        let request = sent(0, &["urn:r:1", "urn:r:2"], &["Hall", "Room"]);
        pretty_assertions::assert_eq!(tenant.sent_in_order(), [request.clone(), request], "{by:?}");
    }
}

/// The entity `id` of the type `kind`, that nobody was asked for yet.
fn asked_for_first(id: &str, kind: &str) -> SplitTarget {
    SplitTarget {
        id: id.parse().expect("an identifier"),
        types: vec![format!("https://example.com/{kind}").parse().expect("a type")],
        holders: TargetHolders::Sources,
        asked: Vec::new(),
    }
}

/// A query that failed as a whole was answered by nobody, and so was one this broker sent
/// to no source since it is a hop of its own. Each Room counts as asked for by the type it
/// is known by alone, and by the block of that type where each type has one. An empty
/// answer without a word of warning is one for both Rooms, both types and both blocks.
#[test]
fn a_query_nobody_answered_says_nothing_of_the_types_beside() {
    let sources = Sources::from(vec![Source::of_each(&["Room", "Hall"], Vec::new()), by_two_blocks(Vec::new())]);
    let targets = [&asked_for_first("urn:r:1", "Room"), &asked_for_first("urn:r:2", "Hall")];
    let unsent = || ForwardedEntities {
        registration_id: None,
        mode: ForwardingMode::Inclusive,
        information: Arc::default(),
        entities: Vec::new(),
        warnings: Vec::new(),
        linked_map: None,
    };
    let said = |place: usize, mut answers: Option<Vec<ForwardedEntities>>| -> Vec<usize> {
        let request = SplitPage::new(&targets).asked_of_holders(vec![sources.registration(place)]);
        let parts = request.queried(answers.as_deref_mut());
        assert!(parts.iter().all(|asked| asked.state.is_none()));
        parts.iter().map(|asked| asked.types.len()).collect()
    };
    for (case, answers, by_one_block, by_two) in [
        ("failed", None, vec![1, 1], vec![1, 1]),
        ("not sent", Some(1), vec![1, 1], vec![1, 1]),
        ("nothing found", Some(0), vec![2, 2], vec![1, 1, 1, 1]),
    ] {
        let entries = || answers.map(|entries| (0..entries).map(|_| unsent()).collect::<Vec<_>>());
        pretty_assertions::assert_eq!((said(0, entries()), said(1, entries())), (by_one_block, by_two), "{case}");
    }
}

/// A request too long for a URL reaches its source in runs of identifiers, each with an
/// answer of its own, and all of them are the answer. Where one run comes with a warning,
/// nobody can tell whom it left out.
#[test]
fn every_run_of_a_long_request_is_part_of_its_answer() {
    let sources = Sources::from(vec![Source::of_each(&["Room", "Hall"], Vec::new())]);
    let targets = [
        &asked_for_first("urn:r:1", "Room"),
        &asked_for_first("urn:r:2", "Hall"),
        &asked_for_first("urn:r:3", "Hall"),
    ];
    let run = |held: &[&str], warnings: Vec<NgsiLdWarning>| ForwardedEntities {
        warnings,
        ..answered_by(&sources.registration(0), held.iter().map(|id| received(part(id, "Hall", &[]))).collect())
    };
    let incomplete = || vec![NgsiLdWarning::new(WarnCode::MiscellaneousWarning, "left out")];
    for (warnings, unheld) in [(Vec::new(), 2), (incomplete(), 1)] {
        let mut runs = [run(&["urn:r:1"], Vec::new()), run(&["urn:r:2"], warnings)];
        let request = SplitPage::new(&targets).asked_of_holders(vec![sources.registration(0)]);
        let parts = request.queried(Some(&mut runs));
        let said: Vec<(&str, bool, usize)> = parts
            .iter()
            .map(|asked| (asked.id.as_str(), asked.state.is_some(), asked.types.len()))
            .collect();
        pretty_assertions::assert_eq!(said, [("urn:r:1", true, 2), ("urn:r:2", true, 2), ("urn:r:3", false, unheld)]);
    }
}

/// Two registrations lead to one source by the same types. Room 1 has its part by the
/// first and none by the second, and is now a Hall too, so it is asked for by the second.
/// The source can't tell the two requests apart, so the first names Room 1 again beside
/// Room 2. The part it answered before stands, whatever it holds by now.
#[test]
fn a_part_stands_where_another_registration_has_it_asked_for_again() {
    let sources = Sources::from(vec![
        Source::of_each(&["Room", "Hall"], Vec::new()),
        Source::of_each(&["Room", "Hall"], Vec::new()),
    ]);
    let (first, mut second) = (sources.registration(0), sources.registration(1));
    second.access.endpoint = first.access.endpoint.clone();
    let mut changed = asked_for_first("urn:r:1", "Room");
    for (registration, held) in [(&first, true), (&second, false)] {
        let answer = held.then(|| received(part("urn:r:1", "Room", &[("humidity", property(60))])));
        let asked = SplitPage::new(&[&changed])
            .asked_of_holders(vec![registration.clone()])
            .queried(Some(&mut [answered_by(registration, answer.into_iter().collect())]));
        changed.asked.extend(asked);
    }
    changed.types.push("https://example.com/Hall".parse().expect("a type"));
    let targets = [&changed, &asked_for_first("urn:r:2", "Room")];
    let request = SplitPage::new(&targets).asked_of_holders(vec![first.clone(), second.clone()]);
    let newer = || {
        ["urn:r:1", "urn:r:2"]
            .map(|id| received(part(id, "Room", &[("humidity", property(70))])))
            .to_vec()
    };
    let parts = request.queried(Some(&mut [answered_by(&first, newer()), answered_by(&second, newer())]));
    let said: Vec<(&Identifier, &str)> = parts.iter().map(|asked| (&asked.registration, asked.id.as_str())).collect();
    pretty_assertions::assert_eq!(said, [(&first.id, "urn:r:2"), (&second.id, "urn:r:1"), (&second.id, "urn:r:2")]);
}

/// What the source of `registration` answers, holding `entities`, to a request by all its
/// blocks.
fn answered_by(registration: &ContextSourceRegistration, entities: Vec<ReceivedState>) -> ForwardedEntities {
    ForwardedEntities {
        registration_id: Some(registration.id.clone()),
        mode: ForwardingMode::Inclusive,
        information: registration.coverage.information.clone().into(),
        entities,
        warnings: Vec::new(),
        linked_map: None,
    }
}

/// Where no request can be written for a registration, one warning stands for all its
/// blocks, whatever each names. The entities asked for by any of them are not asked for
/// by it again.
#[test]
fn one_warning_for_several_blocks_is_about_each_of_them() {
    let sources = Sources::from(vec![by_two_blocks(Vec::new())]);
    let (mut room, mut hall) = (asked_for_first("urn:r:1", "Room"), asked_for_first("urn:r:2", "Hall"));
    let registration = sources.registration(0);
    let parts = SplitPage::new(&[&room, &hall])
        .asked_of_holders(vec![registration.clone()])
        .queried(Some(&mut [ForwardedEntities {
            warnings: vec![NgsiLdWarning::new(WarnCode::MiscellaneousWarning, "not written")],
            ..answered_by(&registration, Vec::new())
        }]));
    for asked in parts {
        let of = if asked.id == room.id { &mut room } else { &mut hall };
        of.asked.push(asked);
    }
    for target in [&room, &hall] {
        assert!(
            registration.coverage.information.iter().all(|block| !target.is_due_at(&registration.id, block)),
            "{target:?}"
        );
    }
}

/// Clause 4.3.6.2: what an auxiliary source answered is remembered as any other answer.
/// Both Rooms are stored here, so it was asked for both at once, and what it holds of
/// Room 1 as a Hall is added once Room 1 is declared one.
#[tokio::test]
async fn an_auxiliary_source_is_not_asked_again_for_what_it_answered() {
    for by in DecidedBy::ALL {
        let hall = part("urn:r:1", "Hall", &[("humidity", property(60))]);
        let tenant = two_that_change_types(vec![Source::of_each(&["Room", "Hall"], vec![hall]).auxiliary()]);
        pretty_assertions::assert_eq!(selected(&tenant, THROUGH_THE_WINGS, by).await, ["urn:s:1"], "{by:?}");
        pretty_assertions::assert_eq!(tenant.sent().len(), 1, "{by:?}");
        pretty_assertions::assert_eq!(selected(&tenant, "room{humidity}>50|floor{humidity}>50", by).await, Vec::<String>::new());
    }
}

/// Clause 4.3.6.2: an auxiliary source is asked for an entity that exists. Room 1 is
/// stored nowhere here, and a source answers that it holds it as a Hall. As long as
/// nobody declares it one it does not exist, and the auxiliary source of Rooms is asked
/// for nothing. It comes to exist once a Station does, without a further request to the
/// holder, and the auxiliary source is asked for it then.
#[tokio::test]
async fn a_part_that_counts_later_brings_the_auxiliary_sources_in() {
    let tenant = || {
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:x:4", "Station", &[("wing", link("urn:r:1", "Hall"))]),
                    part(
                        "urn:s:1",
                        "Sensor",
                        &[
                            ("room", link("urn:r:1", "Room")),
                            ("floor", link("urn:r:2", "Hall")),
                            ("far", link("urn:x:4", "Station")),
                        ],
                    ),
                ],
                ..Store::default()
            },
            Sources::from(vec![
                Source::of_each(&["Room", "Hall"], vec![part("urn:r:1", "Hall", &[("temperature", property(20))])]),
                Source::of_each(&["Room"], vec![part("urn:r:1", "Room", &[("humidity", property(60))])]).auxiliary(),
            ]),
        )
    };
    let of_both = sent(0, &["urn:r:1", "urn:r:2"], &["Hall", "Room"]);
    let of_the_auxiliary = sent(1, &["urn:r:1"], &["Room"]);
    for by in DecidedBy::ALL {
        for (q, answers, requests) in [
            ("room{humidity}>50|floor{level}>5", &[][..], vec![of_both.clone()]),
            (
                "room{level}>5|floor{level}>5|far{wing{humidity}}>50",
                &["urn:s:1"],
                vec![of_both.clone(), of_the_auxiliary.clone()],
            ),
        ] {
            let tenant = tenant();
            pretty_assertions::assert_eq!(selected(&tenant, q, by).await, answers, "{q} by {by:?}");
            pretty_assertions::assert_eq!(tenant.sent_in_order(), requests, "{q} by {by:?}");
        }
    }
}

fn iri(name: &str) -> IriBuf {
    IriBuf::new(format!("https://example.com/{name}")).expect("a valid IRI")
}

/// Clauses 5.7.2.4 and 5.7.2.5: Sensor 1 declares Room 1 a Hall and holds no
/// `temperature`, Sensor 2 declares it a Room and holds one. The source is registered
/// for the `humidity` of Halls. A list that leaves Sensor 1 out leaves nobody who
/// declares Room 1 a Hall. One that only reduces it leaves it a member and a say.
#[tokio::test]
async fn an_entity_the_list_leaves_out_says_nothing_of_a_linked_one() {
    let tenant = || {
        let mut room = part("urn:r:1", "Room", &[("humidity", property(60)), ("level", property(3))]);
        room.types_mut().extend(["https://example.com/Hall".parse().expect("a type")]);
        Tenant::of(
            Store {
                entities: vec![
                    part("urn:s:1", "Sensor", &[("room", link("urn:r:1", "Hall"))]),
                    part("urn:s:2", "Sensor", &[("room", link("urn:r:1", "Room")), ("temperature", property(20))]),
                ],
                ..Store::default()
            },
            Sources::from(vec![Source {
                blocks: vec![block_of_attributes("Room", &["level"]), block_of_attributes("Hall", &["humidity"])],
                ..Source::of_rooms(vec![room])
            }]),
        )
    };
    let q = "room{humidity}>50";
    let term = |name: &str| ExpandedProjectionTerm::Attribute {
        iri: iri(name),
        linked: Vec::new(),
    };
    let projecting = |projection: ExpandedProjection| {
        let mut query = compiled(&named(q));
        query.selection.projected_members = ProjectedMembers::of(&projection);
        query.projection = projection;
        query
    };
    let mut listing = compiled(&named(q));
    listing.selection.attrs = vec![iri("temperature")];
    let removing = |terms: Vec<ExpandedProjectionTerm>| projecting(ExpandedProjection::builder().omit(terms).build());
    for (case, query, answers, requests) in [
        ("no list", compiled(&named(q)), &["urn:s:1", "urn:s:2"][..], 2),
        ("attrs", listing, &[], 1),
        (
            "a pick of an Attribute",
            projecting(ExpandedProjection::builder().pick(vec![term("temperature")]).build()),
            &[],
            1,
        ),
        (
            "a pick with the id",
            projecting(
                ExpandedProjection::builder()
                    .pick(vec![ExpandedProjectionTerm::Id, term("temperature")])
                    .build(),
            ),
            &["urn:s:1", "urn:s:2"],
            2,
        ),
        (
            "an omit of every member",
            removing(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type, term("room")]),
            &[],
            1,
        ),
        ("an omit of an Attribute", removing(vec![term("room")]), &["urn:s:1", "urn:s:2"], 2),
    ] {
        for by in DecidedBy::ALL {
            let tenant = tenant();
            pretty_assertions::assert_eq!(
                by.answered(&tenant, q, &query).await.expect("the filter is decided"),
                answers,
                "{case} by {by:?}"
            );
            pretty_assertions::assert_eq!(tenant.sent().len(), requests, "{case} by {by:?}");
        }
    }
}

/// `count` Sensors, each in a Room of its own that nobody holds.
fn in_rooms_nobody_holds(count: u8) -> Vec<EntityState> {
    let sensor = |n: u8| part(&format!("urn:s:{n}"), "Sensor", &[("room", link(&format!("urn:r:{n}"), "Room"))]);
    (10..10 + count).map(sensor).collect()
}

/// Clause 4.3.6.2: an auxiliary source supplies no missing entity, so the Rooms nobody
/// else is registered for are asked of nobody. The pages after the first leave them
/// out, as those of whole entities do, and they count towards no limit.
#[tokio::test]
async fn targets_only_an_auxiliary_source_is_registered_for_are_listed_once() {
    let tenant = || {
        let store = Store {
            entities: in_rooms_nobody_holds(50),
            ..Store::default()
        };
        let sources = Sources {
            limit: NonZeroU32::MIN,
            ..Sources::from(vec![Source::of_each(&["Room"], Vec::new()).auxiliary()])
        };
        Tenant::of(store, sources)
    };
    let query = compiled(&named("room{humidity}>50"));
    for split in [SplitEntities::Complete, SplitEntities::Split] {
        let tenant = tenant();
        let hops = tenant.service.source_held_hops(&ContextTarget::Live, &query, split).await;
        hops.expect("the Rooms refuse no query");
        pretty_assertions::assert_eq!(tenant.listed().len(), 2, "{split:?}");
        assert!(tenant.sent().is_empty(), "{split:?}");
    }
}

/// Rooms 40 and 50 come after the page that leaves the Rooms out. Room 40 is declared a
/// Hall by another Relationship, and the source of Halls holds it, so the auxiliary
/// source of Rooms adds to it. Room 50 is stored here, so it adds to that too, which it
/// is registered for by its pattern alone where `by_pattern` says so.
#[tokio::test]
async fn an_auxiliary_source_adds_to_a_target_a_listing_left_out_once_it_exists() {
    let tenant = |by_pattern: bool| {
        let mut entities = in_rooms_nobody_holds(5);
        entities.extend([
            part("urn:s:40", "Sensor", &[("room", link("urn:r:40", "Room"))]),
            part("urn:s:41", "Sensor", &[("floor", link("urn:r:40", "Hall"))]),
            part("urn:s:50", "Sensor", &[("room", link("urn:r:50", "Room"))]),
            part("urn:r:50", "Room", &[]),
        ]);
        let humid = |id: &str| part(id, "Room", &[("humidity", property(60))]);
        let registered = if by_pattern {
            json!({"entities": [{"type": "https://example.com/Room", "idPattern": "^urn:r:"}]})
        } else {
            json!({"entities": [{"type": "https://example.com/Room"}]})
        };
        let auxiliary = Source {
            blocks: vec![sonic_rs::from_value(&registered).expect("a registration block")],
            ..Source::of_rooms(vec![humid("urn:r:10"), humid("urn:r:40"), humid("urn:r:50")])
        };
        Tenant::of(
            Store { entities, ..Store::default() },
            Sources::from(vec![
                Source::of("Hall", vec![part("urn:r:40", "Hall", &[("temperature", property(20))])]),
                auxiliary.auxiliary(),
            ]),
        )
    };
    let q = "room{humidity}>50|floor{humidity}>50";
    for by_pattern in [false, true] {
        for by in DecidedBy::ALL {
            let answers = selected(&tenant(by_pattern), q, by).await;
            pretty_assertions::assert_eq!(answers, ["urn:s:40", "urn:s:41", "urn:s:50"], "{by:?}, by a pattern: {by_pattern}");
        }
    }
}

/// Two Sensors name Room 40 by one Relationship, one as a Room and one as a Hall. The page
/// that holds it leaves out what is declared a Room, so it lists it as a Hall alone. The
/// source of Halls holds it, and the auxiliary source of Rooms adds to it.
#[tokio::test]
async fn an_auxiliary_source_adds_by_a_type_left_out_of_the_page_that_lists_its_entity() {
    let tenant = || {
        let mut entities = in_rooms_nobody_holds(5);
        for (n, kind) in [(40, "Room"), (41, "Hall")] {
            entities.push(part(&format!("urn:s:{n}"), "Sensor", &[("room", link("urn:r:40", kind))]));
        }
        let humid = part("urn:r:40", "Room", &[("humidity", property(60))]);
        Tenant::of(
            Store { entities, ..Store::default() },
            Sources::from(vec![
                Source::of("Hall", vec![part("urn:r:40", "Hall", &[("temperature", property(20))])]),
                Source::of_each(&["Room"], vec![humid]).auxiliary(),
            ]),
        )
    };
    for by in DecidedBy::ALL {
        let tenant = tenant();
        pretty_assertions::assert_eq!(selected(&tenant, "room{humidity}>50", by).await, ["urn:s:40", "urn:s:41"], "{by:?}");
        pretty_assertions::assert_eq!(tenant.sent().len(), 2, "{by:?}");
    }
}
