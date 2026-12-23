use crate::executor::{
    capture_progress::{AnsweredOfPage, CaptureProgress, LocalRest, SettledHere},
    captured_pass::CapturePass,
    earlier_observations::EarlierObservations,
    held_scopes::{HeldScopes, ScopeParts},
    history_fixture::{answer, at, identifier, recorded, vehicle},
    instance_walk::InstanceWalk,
    merged_page::{OtherPages, PageParts},
    page_fixture::{LEVEL, level, modified, named, property, query, reduced, whole_pass},
    source_instance_walk::SourceInstanceWalk,
    source_pass::SourcePass,
    split_verdict::SplitVerdict,
    stored_entities::StoredEntities,
    stored_versions::LaterVersions,
    temporal_double::{BranchInstances, holding},
    temporal_page_capture::CapturePage,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{instance_identity::InstanceIdentity, time::rendering::instant_text, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::{
    emptied_entity::EmptiedEntity,
    instance_page::PageDirection,
    window::{TemporalWindow, TimeInterval},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use andromeda_temporal::service::{TemporalRange, TemporalService};
use chrono::{DateTime, Datelike, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{
    iter,
    mem,
    slice,
    sync::{Arc, Mutex},
};

fn answered(numbers: &[u32]) -> ForwardedTemporalEntities {
    answer(numbers.iter().map(|number| vehicle(*number, "Vehicle", &[1], false)).collect())
}

/// A capture that stored vehicle 1, holds an answer of vehicle 2 and of 3
/// asked for beside the query, and was admitted with vehicle 4.
fn progress() -> CaptureProgress {
    let mut progress = CaptureProgress::default();
    progress.captured.insert(identifier(1));
    progress.parts.gather([answered(&[2])]);
    progress.selecting.gather([answered(&[3])]);
    progress.admitted.push(identifier(4));
    progress
}

/// Clause 4.12 counts an entity once, however far the capture is with it.
#[test]
fn the_collection_counts_every_entity_met_once() {
    let progress = progress();
    let met = |numbers: &[u32]| progress.met_with(&SourcePass::answering(vec![answered(numbers)], 10)).len();
    assert_eq!(met(&[]), 4);
    assert_eq!(met(&[1, 2, 3, 4]), 4);
    assert_eq!(met(&[5, 1]), 5);
}

/// Whether a holder names vehicle 1 on a page that holds none of its levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WithoutLevels {
    /// It does, with its Scopes.
    Named,
    /// It leaves the vehicle out.
    LeftOut,
}

/// What one holder has of vehicle 1, and how it answers a query for it.
#[derive(Debug, Clone)]
struct Holder {
    /// The levels.
    levels: Vec<Value>,
    /// The Scope events.
    scopes: Vec<Value>,
    /// The days it holds a level of another vehicle on, which its answers page
    /// through beside.
    of_another: Vec<u32>,
    /// How many levels one answer holds, beside those at the instant a resumed
    /// window opens.
    page: usize,
    /// What an answer without a level is.
    without_levels: WithoutLevels,
}

/// One answer of a holder.
struct HolderPage {
    /// The vehicle, where the answer names it.
    vehicle: Option<TemporalDocument>,
    /// The first and last instant of an answer that is cut short.
    range: Option<(DateTime<Utc>, DateTime<Utc>)>,
}

impl Holder {
    /// The holder of `levels`, all of which one answer holds.
    fn of(levels: Vec<Value>) -> Holder {
        Holder {
            levels,
            scopes: Vec::new(),
            of_another: Vec::new(),
            page: usize::MAX,
            without_levels: WithoutLevels::Named,
        }
    }

    /// This holder answering `page` levels at once.
    fn paging(self, page: usize) -> Holder {
        Holder { page, ..self }
    }

    /// This holder answering a level of another vehicle on each of `days` too.
    fn beside_another(self, days: impl IntoIterator<Item = u32>) -> Holder {
        Holder {
            of_another: days.into_iter().collect(),
            ..self
        }
    }

    /// This holder with the Scope `/a` set on each of `days`.
    fn scoped(self, days: &[u32]) -> Holder {
        let scopes = days.iter().map(|day| property("/a", *day)).collect();
        Holder { scopes, ..self }
    }

    /// What it answers of the vehicle over `window`.
    fn page_over(&self, window: TemporalWindow, direction: PageDirection) -> HolderPage {
        let held = [(LEVEL, &self.levels), (properties::SCOPE.as_str(), &self.scopes)];
        let mut members = json!({});
        for (name, instances) in held.into_iter().filter(|(_, instances)| !instances.is_empty()) {
            members[name] = json!(instances);
        }
        let mut document = recorded(1, &members);
        document.retain_within(window);
        let counted = |instant: &DateTime<Utc>| direction != PageDirection::Forward || Some(instant) != window.interval.opening();
        let mut instants: Vec<DateTime<Utc>> = document
            .axis_instances()
            .filter_map(|(_, instance)| instance.instant_on(window.timeproperty))
            .chain(self.of_another.iter().map(|day| at(*day)).filter(|instant| window.interval.holds(*instant)))
            .filter(counted)
            .collect();
        instants.sort_unstable();
        if direction != PageDirection::Forward {
            instants.reverse();
        }
        let cut = (instants.len() > self.page).then(|| instants[self.page - 1]);
        if let Some(cut) = cut {
            document.retain_instants(window.timeproperty, |instant| direction.holds(cut, instant));
        }
        let named = document.holds_data() || (self.without_levels == WithoutLevels::Named && document.instance_count() > 0);
        HolderPage {
            vehicle: named.then_some(document),
            range: cut.map(|cut| (cut.min(instants[0]), cut.max(instants[0]))),
        }
    }

    /// What it answers as the source of registration `number`.
    fn answer_over(&self, number: usize, window: TemporalWindow, direction: PageDirection) -> ForwardedTemporalEntities {
        let HolderPage { vehicle, range } = self.page_over(window, direction);
        let partial = range.map(|(least, most)| {
            let (range, size) = match direction {
                PageDirection::Forward => ((least, most), "*".to_owned()),
                PageDirection::Backward { requested } => ((most, least), requested.to_string()),
            };
            let written = format!("DateTime {}-{}/{size}", instant_text(range.0), instant_text(range.1));
            PartialPage::Ranged(written.parse().expect("a valid content range"))
        });
        ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{number}").parse().expect("a valid identifier")),
            partial_pages: partial.into_iter().collect(),
            ..answer(vehicle.into_iter().collect())
        }
    }
}

/// What a capture stored in the Snapshot's branch of vehicle 1, and what it
/// took.
#[derive(Debug, Default)]
struct Captured {
    /// The levels, a write replacing the one its `instanceId` names.
    levels: Vec<InstanceDocument>,
    /// The days of the Scope events, which no write replaces.
    scopes: Vec<u32>,
    /// The passes over the sources.
    passes: usize,
    /// The pages of this broker's own instances read.
    local_reads: usize,
    /// The most instances the sources answered that waited for a later pass.
    most_waiting: usize,
}

impl Captured {
    /// Each level by the day it was observed on, oldest first.
    fn levels(&self) -> Vec<(u32, i64)> {
        let mut levels: Vec<(u32, i64)> = self.levels.iter().map(level).collect();
        levels.sort_unstable();
        levels
    }
}

/// A capture of vehicle 1 by the reduction, the walks and the progress a capture
/// runs on, over holders that answer as they are told.
struct Rig<'r> {
    /// The query.
    params: &'r AdmittedTemporalRequest,
    /// The window it is captured over.
    window: TimeInterval,
    /// The service that says what the branch holds.
    temporal: &'r TemporalService,
    /// What the branch holds, as the service says it.
    branch: &'r Mutex<BranchInstances>,
    /// What this broker holds.
    here: &'r Holder,
    /// What is stored.
    captured: Captured,
}

impl Rig<'_> {
    /// Store `documents`, as a write into the branch does.
    fn store(&mut self, documents: &[TemporalDocument], progress: &mut CaptureProgress) {
        let mut branch = self.branch.lock().expect("no test panics holding the branch");
        for document in documents {
            progress.captured.extend(document.id().cloned());
            for (name, instance) in document.instances() {
                if name.is_scope() {
                    let set = instance.instant_on(TimeProp::Observed).expect("a Scope event is observed");
                    self.captured.scopes.push(set.day());
                    continue;
                }
                if let Some(instance_id) = instance.instance_id() {
                    self.captured.levels.retain(|held| held.instance_id() != Some(instance_id));
                    let observed_at = instance.instant_on(TimeProp::Observed);
                    branch.held.insert(InstanceIdentity::from_identifier(instance_id.clone()), observed_at);
                }
                self.captured.levels.push(instance.clone());
            }
        }
    }

    /// Store `page` of `pass`, page after page of what this broker holds.
    async fn capture_page(&mut self, pass: CapturePass<'_>, page: CapturePage, progress: &mut CaptureProgress) {
        let CapturePage { entity_ids, mut held_here } = page;
        let answered = AnsweredOfPage::of(&progress.parts, &entity_ids, pass);
        let mut observed = EarlierObservations::default();
        let rest = loop {
            let here = match &mut held_here {
                Some(walk) => {
                    self.captured.local_reads += 1;
                    let window = TemporalWindow::builder()
                        .interval(walk.interval())
                        .timeproperty(self.params.timeproperty_or_default())
                        .build();
                    let HolderPage { vehicle, range } = self.here.page_over(window, direction_of(self.params));
                    let range = range.map(|observed| TemporalRange {
                        interval: walk.interval(),
                        observed: Some(observed),
                        direction: direction_of(self.params),
                        next: None,
                    });
                    let histories = vehicle.into_iter().map(TemporalHistory::Instances).collect();
                    progress
                        .settle_here(walk, pass, &entity_ids, histories, range.as_ref())
                        .expect("a page to read on from")
                }
                None => SettledHere::none(pass.settled),
            };
            let parts = PageParts {
                held_here: here.histories,
                answered: progress.parts.take(&entity_ids, here.settled),
                emptied: EmptiedEntity::LeftOut,
            };
            let others = progress.others(pass, &answered, here.rest);
            let mut documents = reduced(self.temporal, pass, parts, others).await;
            if let Some(earlier) = &progress.earlier {
                earlier
                    .keep_current(self.temporal, &ContextTarget::Live, &mut documents)
                    .await
                    .expect("the branch is read");
                observed.remember(&documents);
            }
            self.store(&documents, progress);
            if here.rest != LocalRest::NextPage {
                break here.rest;
            }
        };
        progress.forget_pages(pass, &entity_ids);
        if let Some(scopes) = progress.scopes.take_of_page() {
            self.capture_scopes(scopes, progress).await;
        }
        if let Some(earlier) = &mut progress.earlier {
            earlier.extend(observed);
        }
        if rest == LocalRest::LaterPass {
            progress.read_on.push(CapturePage { entity_ids, held_here });
        }
    }

    /// Store the Scopes held apart in `scopes`.
    async fn capture_scopes(&mut self, mut scopes: HeldScopes, progress: &mut CaptureProgress) {
        let ScopeParts { held_here, answered } = scopes.take(&[identifier(1)], EmptiedEntity::LeftOut);
        let parts = PageParts {
            held_here,
            answered,
            emptied: EmptiedEntity::Answered,
        };
        let others = OtherPages {
            last_n: None,
            entities: &mut StoredEntities::default(),
            versions: &mut progress.versions,
            later: LaterVersions::Nothing,
        };
        let verdict = SplitVerdict::default();
        let pass = CapturePass {
            interval: self.window,
            ..whole_pass(self.params, &verdict)
        };
        let documents = reduced(self.temporal, pass, parts, others).await;
        self.store(&documents, progress);
    }
}

/// The direction the pages of `params` run in (clause 6.3.10).
fn direction_of(params: &AdmittedTemporalRequest) -> PageDirection {
    params.last_n.map_or(PageDirection::Forward, |requested| PageDirection::Backward { requested })
}

/// What a capture of the query `members` writes, held to `last_n`, stores of
/// vehicle 1, which this broker holds as `here` and the sources as `sources`,
/// beside how many instances it asked the branch for.
async fn captured(members: &Value, last_n: Option<u32>, here: &Holder, sources: &[Holder]) -> (Captured, usize) {
    captured_since(1, members, last_n, here, sources).await
}

/// [`captured`] over the window that opens on `day`.
async fn captured_since(day: u32, members: &Value, last_n: Option<u32>, here: &Holder, sources: &[Holder]) -> (Captured, usize) {
    let branch = Arc::new(Mutex::new(BranchInstances::default()));
    let temporal = holding(Arc::clone(&branch));
    let params = query(&temporal, members, last_n);
    let timeproperty = params.timeproperty_or_default();
    let over = |interval| TemporalWindow::builder().interval(interval).timeproperty(timeproperty).build();
    let window = TimeInterval::After(at(day));
    let mut rig = Rig {
        params: &params,
        window,
        temporal: &temporal,
        branch: &branch,
        here,
        captured: Captured::default(),
    };
    let mut progress = CaptureProgress::default();
    let mut walk = SourceInstanceWalk::new(window, timeproperty, params.last_n);
    let verdict = SplitVerdict::default();
    let mut next = Some(window);
    while let Some(interval) = next {
        let answers = sources.iter().enumerate();
        let answers = answers.map(|(number, source)| source.answer_over(number, over(interval), direction_of(&params)));
        let mut pass = SourcePass::answering(answers.collect(), 10);
        pass.settle(&mut walk);
        let settled = walk.settled();
        if rig.captured.passes == 0 {
            progress.begin(over(window), params.last_n, settled);
            progress.read_on.push(CapturePage {
                entity_ids: vec![identifier(1)],
                held_here: Some(InstanceWalk::new(window, timeproperty, params.last_n)),
            });
        }
        rig.captured.passes += 1;
        progress.gather(pass);
        let pass = CapturePass {
            params: &params,
            interval,
            settled,
            verdict: &verdict,
        };
        for page in mem::take(&mut progress.read_on) {
            rig.capture_page(pass, page, &mut progress).await;
        }
        let elsewhere = CapturePage {
            entity_ids: vec![identifier(1)],
            held_here: None,
        };
        rig.capture_page(pass, elsewhere, &mut progress).await;
        let waiting = progress.parts.of(&[identifier(1)]).map(TemporalHistory::instance_count).sum();
        rig.captured.most_waiting = rig.captured.most_waiting.max(waiting);
        next = walk.next_pass().expect("a pass to read on from");
    }
    if let Some(scopes) = progress.scopes.take_of_capture() {
        rig.capture_scopes(scopes, &mut progress).await;
    }
    let captured = rig.captured;
    let asked = branch.lock().expect("no test panics holding the branch").asked;
    (captured, asked)
}

/// A level of 5 on each of `days`.
fn others(days: impl IntoIterator<Item = u32>) -> Vec<Value> {
    days.into_iter().map(|day| property(5, day)).collect()
}

/// `levels` and the version of the instance x that is `value`, observed on
/// `day`.
fn with_shared(mut levels: Vec<Value>, value: i64, day: u32) -> Vec<Value> {
    levels.push(named(property(value, day), "x"));
    levels
}

/// Clause 4.5.5.3 provides the version observed later, whichever holder has it
/// and on whichever page of a source it comes, the first of one and the last of
/// another included.
#[tokio::test]
async fn the_version_observed_later_is_stored_whichever_pass_answers_it() {
    let filling = || others(2..=19);
    for (later, older) in [(20, 3), (20, 12), (12, 3), (3, 2)] {
        let latest = || with_shared(vec![], 2, later);
        let oldest = || with_shared(vec![], 1, older);
        let paging = |shared: Vec<Value>| Holder::of([filling(), shared].concat()).paging(4);
        let nothing = || Holder::of(vec![]);
        for (held_by, here, sources) in [
            ("this broker", Holder::of(latest()), vec![paging(oldest())]),
            ("this broker, in pages", Holder::of(latest()).paging(1), vec![paging(oldest())]),
            ("the source", Holder::of(oldest()), vec![paging(latest())]),
            ("a source in one page", nothing(), vec![Holder::of(latest()), paging(oldest())]),
            ("a source in several", nothing(), vec![Holder::of(oldest()), paging(latest())]),
            ("one of two in several", nothing(), vec![paging(oldest()), Holder::of(latest()).paging(1)]),
        ] {
            for last_n in [None, Some(30)] {
                let (captured, asked) = captured(&json!({}), last_n, &here, &sources).await;
                let kept: Vec<(u32, i64)> = captured.levels().into_iter().filter(|(_, value)| *value != 5).collect();
                assert_eq!(kept, [(later, 2)], "day {later} held by {held_by}, day {older} elsewhere, lastN {last_n:?}");
                assert_eq!(captured.levels.len(), 19, "held by {held_by}, lastN {last_n:?}");
                assert!(captured.passes > 1);
                assert_eq!(asked, 0, "the order of the passes tells");
            }
        }
    }
}

/// An instance answered without an `instanceId` is told by what it holds, so it
/// is stored once only where the parts of the holders come together.
#[tokio::test]
async fn an_instance_two_holders_state_without_an_instance_id_is_stored_once() {
    let here = Holder::of(others([3, 11, 20]));
    let source = Holder::of(others(2..=20)).paging(4);
    for last_n in [None, Some(30)] {
        let (captured, _) = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
        let days: Vec<u32> = captured.levels().into_iter().map(|(day, _)| day).collect();
        assert_eq!(days, (2..=20).collect::<Vec<u32>>(), "lastN {last_n:?}");
    }
}

/// A source that maintains no `instanceId` (clause 4.5.7) states what this broker
/// recorded, on whichever page of either the instance is. It is one, by the
/// `instanceId` given here, and two alike a holder has are two.
#[tokio::test]
async fn an_instance_a_source_answers_without_its_instance_id_is_stored_once() {
    let recorded_here = || (1..=20).map(|day| named(property(5, day), &day.to_string())).collect::<Vec<Value>>();
    let every_day: Vec<u32> = (1..=20).collect();
    for shared_on in [2, 11, 19] {
        for page_here in [3, usize::MAX] {
            for page_there in [2, usize::MAX] {
                for last_n in [None, Some(30)] {
                    for alike in [1, 2] {
                        let there = others(iter::repeat_n(shared_on, alike).chain([1, 12, 20]));
                        let here = Holder::of(recorded_here()).paging(page_here).scoped(&[4]);
                        let source = Holder::of(there).paging(page_there).scoped(&[4]);
                        let (captured, asked) = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
                        let label = format!("day {shared_on} {alike} times, {page_here} at once here and {page_there} there, lastN {last_n:?}");
                        let mut days: Vec<u32> = captured.levels().into_iter().map(|(day, _)| day).collect();
                        let unnamed = captured.levels.iter().filter(|level| level.instance_id().is_none()).count();
                        assert_eq!(unnamed, alike - 1, "{label}");
                        days.dedup();
                        assert_eq!((days.len(), captured.levels.len()), (every_day.len(), every_day.len() + alike - 1), "{label}");
                        assert_eq!((&captured.scopes[..], asked), (&[4][..], 0), "{label}");
                    }
                }
            }
        }
    }
}

/// Over `modifiedAt` a later pass can hold the version observed earlier, which
/// doesn't take the place of the other. The branch is asked for an instance
/// observed before one stored of its attribute, and for no other.
#[tokio::test]
async fn the_passes_of_a_query_over_modified_at_keep_the_version_observed_later() {
    let over = json!({"timeproperty": "modifiedAt"});
    let written = |value: i64, observed: u32, day: u32| modified(property(value, observed), day);
    let filling = |observed: u32| -> Vec<Value> { (2..=9).map(|day| written(5, observed, day)).collect() };
    let shared = |value: i64, observed: u32, day: u32| named(written(value, observed, day), "x");
    for (first, last, others_on, kept, lookups) in [
        (shared(2, 20, 2), shared(1, 10, 9), 21, (20, 2), 1),
        (shared(1, 10, 2), shared(2, 20, 9), 21, (20, 2), 1),
        (shared(1, 10, 2), shared(2, 20, 9), 11, (20, 2), 0),
        (shared(1, 10, 2), shared(2, 10, 9), 10, (10, 2), 0),
    ] {
        for (held_by, here, sources) in [
            (
                "this broker first",
                vec![first.clone()],
                vec![Holder::of([filling(others_on), vec![last.clone()]].concat()).paging(3)],
            ),
            (
                "a source first",
                vec![last.clone()],
                vec![Holder::of([filling(others_on), vec![first.clone()]].concat()).paging(3)],
            ),
            (
                "one of two sources first",
                vec![],
                vec![
                    Holder::of(vec![first.clone()]),
                    Holder::of([filling(others_on), vec![last.clone()]].concat()).paging(3),
                ],
            ),
        ] {
            let (captured, asked) = captured(&over, None, &Holder::of(here), &sources).await;
            let shared: Vec<(u32, i64)> = captured.levels().into_iter().filter(|(_, value)| *value != 5).collect();
            assert_eq!(shared, [kept], "held by {held_by}, the others observed on day {others_on}");
            assert_eq!(asked, lookups, "held by {held_by}, the others observed on day {others_on}");
        }
    }
}

/// A Scope event has no `instanceId` (clause 4.5.6), so one two holders recorded
/// is one by what it holds, whichever pass brings it. A source may leave out of
/// a page an entity it holds no instance of there.
#[tokio::test]
async fn a_scope_event_two_holders_recorded_is_stored_once() {
    for scoped_on in [2, 15] {
        for (last_n, held_here, held_there) in [(None, 3, 20), (None, 20, 20), (Some(30), 20, 3), (Some(30), 3, 3)] {
            for without_levels in [WithoutLevels::Named, WithoutLevels::LeftOut] {
                let here = Holder::of(others([held_here])).scoped(&[scoped_on]);
                let there = Holder::of(others([held_there])).scoped(&[scoped_on]);
                let source = Holder {
                    without_levels,
                    ..there.beside_another(5..=14).paging(4)
                };
                let (captured, _) = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
                let label = format!("{without_levels:?}, lastN {last_n:?}, set on day {scoped_on}, levels on {held_here} and {held_there}");
                assert!(captured.passes > 1, "{label}");
                assert_eq!(captured.scopes, [scoped_on], "{label}");
            }
        }
    }
}

/// Clause 4.18: the Scope in force when the window opens is of the entity, though
/// a source answers it with a page holding no instance of the entity. The latest
/// set by then is in force, whichever holder set it, and one of a source without
/// an instance in the window is none (clause 5.7.4.4).
#[tokio::test]
async fn the_scope_in_force_when_the_window_opens_is_stored_with_the_entity() {
    let window = 4;
    for last_n in [None, Some(30)] {
        let late = if last_n.is_none() { 20 } else { 5 };
        let there = |levels: Vec<u32>, scopes: &[u32]| Holder::of(others(levels)).scoped(scopes).beside_another(6..=14).paging(4);
        for (label, here, source, kept) in [
            ("the source alone", Holder::of(vec![]), there(vec![late], &[2]), vec![2]),
            (
                "both, the source later",
                Holder::of(others([10])).scoped(&[2]),
                there(vec![late], &[3]),
                vec![3],
            ),
            (
                "both, this broker later",
                Holder::of(others([10])).scoped(&[3]),
                there(vec![late], &[2, 7]),
                vec![3, 7],
            ),
            ("a source without a level", Holder::of(others([10])), there(vec![], &[2]), vec![]),
        ] {
            let (captured, _) = captured_since(window, &json!({}), last_n, &here, slice::from_ref(&source)).await;
            assert_eq!(captured.scopes, kept, "{label}, lastN {last_n:?}");
            assert!(captured.passes > 1);
        }
    }
}

/// What the capture reads and holds grows with the pages, not with the passes
/// times the history: this broker's part is read once and one page more in each
/// pass, and of what a source answered no more than a page waits.
#[tokio::test]
async fn a_capture_in_passes_reads_the_part_held_here_once() {
    let of_every_day = |page: usize| Holder::of((1..=30).map(|day| named(property(5, day), &day.to_string())).collect()).paging(page);
    let (captured, _) = captured(&json!({}), None, &of_every_day(5), &[of_every_day(2), of_every_day(6)]).await;
    let days: Vec<u32> = captured.levels().into_iter().map(|(day, _)| day).collect();
    assert_eq!(days, (1..=30).collect::<Vec<u32>>());
    assert_eq!(captured.passes, 15);
    assert!(captured.local_reads <= 30 / 5 + captured.passes, "{} reads", captured.local_reads);
    assert!(captured.most_waiting <= 6 + 1, "{} instances waited", captured.most_waiting);
}

/// Sources that answer in one pass cost no read beside the pages of the part held
/// here, and store everything with the first.
#[tokio::test]
async fn a_capture_in_one_pass_reads_each_page_held_here_once() {
    let here = Holder::of(with_shared(others(1..=20), 1, 12)).paging(5).scoped(&[3]);
    let source = Holder::of(with_shared(others([4]), 2, 25)).scoped(&[3, 6]);
    let (captured, _) = captured(&json!({}), None, &here, slice::from_ref(&source)).await;
    assert_eq!((captured.passes, captured.local_reads, captured.most_waiting), (1, 4, 0));
    assert_eq!(captured.scopes, [3, 6]);
    let shared: Vec<(u32, i64)> = captured.levels().into_iter().filter(|(_, value)| *value != 5).collect();
    assert_eq!(shared, [(25, 2)]);
}
