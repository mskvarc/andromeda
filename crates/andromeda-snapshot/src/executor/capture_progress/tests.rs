use crate::executor::{
    branch_histories::{BranchHistories, SettledDocument},
    capture_progress::{CaptureProgress, LocalRest, SettledHere},
    captured_pass::CapturePass,
    held_scopes::{HeldScopes, ScopeParts},
    history_fixture::{answer, at, identifier, recorded, scope_row, vehicle},
    instance_walk::InstanceWalk,
    left_out_versions::LeftOutVersions,
    materialized_entities::MaterializedEntities,
    merged_last_n::MergedLastN,
    merged_page::{OtherPages, PageParts},
    page_fixture::{LEVEL, created, level, modified, named, property, query, reduced, whole_pass},
    source_instance_walk::SourceInstanceWalk,
    source_pass::SourcePass,
    split_verdict::SplitVerdict,
    stored_entities::StoredEntities,
    temporal_double::{BranchInstances, holding},
    temporal_page_capture::CapturePage,
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{
    time::{date_time::NgsiLdDateTime, rendering::instant_text},
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetFilter,
    temporal::{
        emptied_entity::EmptiedEntity,
        instance_page::PageDirection,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use andromeda_temporal::service::{TemporalRange, TemporalService};
use chrono::{DateTime, Datelike, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{JsonValueMutTrait, JsonValueTrait, Value, json};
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
    let mut progress = CaptureProgress::after(BranchHistories::beside(MaterializedEntities::default(), Utc::now()));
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

/// What the queries of a Snapshot stored in its branch of vehicle 1, and what
/// that took.
#[derive(Debug, Default)]
struct Captured {
    /// The levels.
    levels: Vec<InstanceDocument>,
    /// The days of the Scope events.
    scopes: Vec<u32>,
    /// The passes over the sources.
    passes: usize,
    /// The pages of this broker's own instances read.
    local_reads: usize,
    /// The most instances the sources answered that waited for a later pass.
    most_waiting: usize,
    /// How often the branch was read.
    branch_reads: usize,
    /// How often the Scopes held here were read beside the pages.
    scope_reads: usize,
}

impl Captured {
    /// Each level by the day it was observed on, oldest first.
    fn levels(&self) -> Vec<(u32, i64)> {
        let mut levels: Vec<(u32, i64)> = self.levels.iter().map(level).collect();
        levels.sort_unstable();
        levels
    }

    /// Those of [`Captured::levels`] whose value is not the 5 of [`others`].
    fn shared(&self) -> Vec<(u32, i64)> {
        self.levels().into_iter().filter(|(_, value)| *value != 5).collect()
    }
}

/// A query a Snapshot captures.
#[derive(Clone, Copy)]
struct Asked<'q> {
    /// The day its window opens on.
    since: u32,
    /// The members it writes.
    members: &'q Value,
    /// Its `lastN`.
    last_n: Option<u32>,
}

/// A capture of vehicle 1 by the reduction, the walks and the progress a capture
/// runs on, over holders that answer as they are told.
struct Rig<'r> {
    /// The query.
    params: &'r AdmittedTemporalRequest,
    /// The window it is captured over.
    window: TimeInterval,
    /// The service that reads the branch.
    temporal: &'r TemporalService,
    /// The branch.
    branch: &'r Mutex<BranchInstances>,
    /// What this broker holds.
    here: &'r Holder,
    /// What the capture took so far.
    captured: &'r mut Captured,
}

impl Rig<'_> {
    /// Store `documents`, as a write into the branch does.
    fn store(&mut self, documents: &[SettledDocument], progress: &mut CaptureProgress) {
        let mut branch = self.branch.lock().expect("no test panics holding the branch");
        for settled in documents {
            progress.captured.extend(settled.document.id().cloned());
            branch.store(settled, progress.histories.mark());
        }
    }

    /// Store `page` of `pass`, page after page of what this broker holds.
    async fn capture_page(&mut self, pass: CapturePass<'_>, page: CapturePage, progress: &mut CaptureProgress) {
        let CapturePage { entity_ids, mut held_here } = page;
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
                versions: None,
            };
            let documents = reduced(self.temporal, pass, parts, progress.others(pass)).await;
            self.store(&documents, progress);
            if here.rest != LocalRest::NextPage {
                break here.rest;
            }
        };
        progress.forget_pages(pass, &entity_ids);
        if let Some(scopes) = progress.scopes.take_of_page() {
            self.capture_scopes(scopes, progress).await;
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
            versions: None,
        };
        let verdict = SplitVerdict::default();
        let pass = CapturePass {
            interval: self.window,
            ..whole_pass(self.params, &verdict)
        };
        let others = OtherPages {
            last_n: None,
            entities: &mut StoredEntities::default(),
            ..progress.others(pass)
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
/// vehicle 1, which this broker holds as `here` and the sources as `sources`.
async fn captured(members: &Value, last_n: Option<u32>, here: &Holder, sources: &[Holder]) -> Captured {
    captured_by(&[Asked { since: 1, members, last_n }], here, sources).await
}

/// What a capture of the queries `asked` stores of vehicle 1, one after the
/// other, as [`captured`] runs one.
async fn captured_by(asked: &[Asked<'_>], here: &Holder, sources: &[Holder]) -> Captured {
    let mut branch = BranchInstances::default();
    let scoped_on = here.scopes.iter().map(|event| {
        let written = event["https://uri.etsi.org/ngsi-ld/observedAt"][0]["@value"].as_str().expect("an instant");
        written.parse::<NgsiLdDateTime>().expect("a valid instant").get().day()
    });
    branch.scopes_here.insert(identifier(1), scoped_on.map(|day| scope_row("/a", day)).collect());
    let branch = Arc::new(Mutex::new(branch));
    let temporal = holding(Arc::clone(&branch));
    let mut captured = Captured::default();
    let mut histories = BranchHistories::beside(MaterializedEntities::default(), Utc::now());
    for asked in asked {
        let window = TimeInterval::After(at(asked.since));
        let mut params = query(&temporal, asked.members, asked.last_n);
        params.set_interval(window);
        let rig = Rig {
            params: &params,
            window,
            temporal: &temporal,
            branch: &branch,
            here,
            captured: &mut captured,
        };
        histories = rig.capture(sources, histories).await;
    }
    let branch = branch.lock().expect("no test panics holding the branch");
    captured.branch_reads = branch.reads;
    captured.scope_reads = branch.scope_reads;
    for (name, instance) in branch.of(&identifier(1)) {
        if name.is_scope() {
            let set = instance.instant_on(TimeProp::Observed).expect("a Scope event is observed");
            captured.scopes.push(set.day());
        } else {
            captured.levels.push(instance.clone());
        }
    }
    captured
}

impl Rig<'_> {
    /// Capture the query, which `sources` answer too, into a branch that holds
    /// `histories`.
    async fn capture(mut self, sources: &[Holder], histories: BranchHistories) -> BranchHistories {
        let params = self.params;
        let window = self.window;
        let timeproperty = params.timeproperty_or_default();
        let over = |interval| TemporalWindow::builder().interval(interval).timeproperty(timeproperty).build();
        let mut progress = CaptureProgress::after(histories);
        let mut walk = SourceInstanceWalk::new(window, timeproperty, params.last_n);
        let verdict = SplitVerdict::default();
        let mut next = Some(window);
        while let Some(interval) = next {
            let answers = sources.iter().enumerate();
            let answers = answers.map(|(number, source)| source.answer_over(number, over(interval), direction_of(params)));
            let mut pass = SourcePass::answering(answers.collect(), 10);
            if interval == window {
                let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
                progress.left_out = LeftOutVersions::of(pass.answers(), &datasets, over(window));
            }
            pass.settle(&mut walk);
            let settled = walk.settled();
            if interval == window {
                progress.begin(over(window), params.last_n, settled);
                progress.read_on.push(CapturePage {
                    entity_ids: vec![identifier(1)],
                    held_here: Some(InstanceWalk::new(window, timeproperty, params.last_n)),
                });
            }
            self.captured.passes += 1;
            progress.gather(pass);
            let pass = CapturePass {
                params,
                interval,
                settled,
                verdict: &verdict,
            };
            for page in mem::take(&mut progress.read_on) {
                self.capture_page(pass, page, &mut progress).await;
            }
            let elsewhere = CapturePage {
                entity_ids: vec![identifier(1)],
                held_here: None,
            };
            self.capture_page(pass, elsewhere, &mut progress).await;
            let waiting = progress.parts.of(&[identifier(1)]).map(TemporalHistory::instance_count).sum();
            self.captured.most_waiting = self.captured.most_waiting.max(waiting);
            next = walk.next_pass();
        }
        assert!(progress.last_n.as_ref().is_none_or(MergedLastN::is_empty), "nothing of a stored entity is held");
        if let Some(scopes) = progress.scopes.take_of_capture() {
            self.capture_scopes(scopes, &mut progress).await;
        }
        progress.into_histories()
    }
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
                let captured = captured(&json!({}), last_n, &here, &sources).await;
                assert_eq!(
                    captured.shared(),
                    [(later, 2)],
                    "day {later} held by {held_by}, day {older} elsewhere, lastN {last_n:?}"
                );
                assert_eq!(captured.levels.len(), 19, "held by {held_by}, lastN {last_n:?}");
                assert!(captured.passes > 1);
                assert!(last_n.is_some() || captured.branch_reads == 0, "the order of the passes tells");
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
        let captured = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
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
                        let captured = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
                        let label = format!("day {shared_on} {alike} times, {page_here} at once here and {page_there} there, lastN {last_n:?}");
                        let mut days: Vec<u32> = captured.levels().into_iter().map(|(day, _)| day).collect();
                        let is_recorded_here =
                            |level: &&InstanceDocument| level.instance_id().is_some_and(|id| id.as_str().starts_with("urn:ngsi-ld:instance:"));
                        let unnamed = captured.levels.len() - captured.levels.iter().filter(is_recorded_here).count();
                        assert_eq!(unnamed, alike - 1, "{label}");
                        days.dedup();
                        assert_eq!((days.len(), captured.levels.len()), (every_day.len(), every_day.len() + alike - 1), "{label}");
                        assert_eq!(captured.scopes, [4], "{label}");
                        assert!(last_n.is_some() || captured.branch_reads == 0, "{label}");
                    }
                }
            }
        }
    }
}

/// Clause 4.5.5.3 takes the version observed later, or else the one modified
/// later. Over the other Temporal Properties the pages follow neither, so the
/// first of them can hold the current one.
#[tokio::test]
async fn the_current_version_stays_whichever_property_the_pages_follow() {
    let written = |value: i64, observed: Option<u32>, created_on: u32, modified_on: u32| {
        let mut level = created(modified(property(value, observed.unwrap_or(1)), modified_on), created_on);
        if observed.is_none() {
            let members = level.as_object_mut().expect("an instance");
            members.remove(&"https://uri.etsi.org/ngsi-ld/observedAt");
        }
        level
    };
    for over in ["createdAt", "modifiedAt"] {
        let filling: Vec<Value> = (4..=12).map(|day| written(5, Some(day), day, day)).collect();
        for (label, observed, modified_on, kept) in [
            ("observed later", [Some(20), Some(10)], [2, 15], 1),
            ("observed later, the other", [Some(10), Some(20)], [2, 15], 2),
            ("modified later", [None, None], [22, 15], 1),
            ("modified later, the other", [None, None], [3, 15], 2),
            ("modified later, observed at once", [Some(9), Some(9)], [22, 15], 1),
        ] {
            let first = || named(written(1, observed[0], 2, modified_on[0]), "x");
            let last = || named(written(2, observed[1], 14, modified_on[1]), "x");
            let paging = |shared: Value| Holder::of([filling.clone(), vec![shared]].concat()).paging(3);
            for (held_by, here, sources) in [
                ("this broker and a source", vec![first()], vec![paging(last())]),
                ("a source and this broker", vec![last()], vec![paging(first())]),
                ("two sources", vec![], vec![Holder::of(vec![first()]), paging(last())]),
                ("two sources, the other", vec![], vec![paging(first()), Holder::of(vec![last()])]),
            ] {
                for last_n in [None, Some(30)] {
                    let captured = captured(&json!({"timeproperty": over}), last_n, &Holder::of(here.clone()), &sources).await;
                    let values: Vec<i64> = captured.shared().into_iter().map(|(_, value)| value).collect();
                    assert_eq!(values, [kept], "{label}, over {over}, held by {held_by}, lastN {last_n:?}");
                    assert_eq!(captured.levels.len(), 10, "{label}, over {over}, held by {held_by}, lastN {last_n:?}");
                    assert!(captured.branch_reads <= captured.passes * 4, "{} reads", captured.branch_reads);
                }
            }
        }
    }
}

/// Two holders recorded one observation at different times, so over `createdAt`
/// it stands on two pages. It is one instance unless each names it (clause 4.5.7),
/// and counts once towards `lastN`.
#[tokio::test]
async fn an_instance_recorded_at_two_times_is_stored_once() {
    let written = |value: i64, observed: u32, day: u32| created(modified(property(value, observed), day), day);
    let filling: Vec<Value> = (4..=12).map(|day| written(5, day, day)).collect();
    for (label, first, last, stored) in [
        ("neither names it", written(1, 7, 2), written(1, 7, 14), vec![""]),
        ("the first names it", named(written(1, 7, 2), "a"), written(1, 7, 14), vec!["a"]),
        ("the last names it", written(1, 7, 2), named(written(1, 7, 14), "b"), vec!["b"]),
        ("each names it", named(written(1, 7, 2), "a"), named(written(1, 7, 14), "b"), vec!["a", "b"]),
    ] {
        // The first is older than every other level, so of the last 6 it is none.
        for last_n in [None, Some(30), Some(6)] {
            let sources = [
                Holder::of([filling.clone(), vec![last.clone()]].concat()).paging(3),
                Holder::of(vec![first.clone()]),
            ];
            let captured = captured(&json!({"timeproperty": "createdAt"}), last_n, &Holder::of(vec![]), &sources).await;
            let shared = captured.levels.iter().filter(|instance| level(instance).1 == 1);
            let mut names: Vec<&str> = shared
                .map(|instance| {
                    instance
                        .instance_id()
                        .and_then(|id| id.as_str().strip_prefix("urn:ngsi-ld:instance:"))
                        .unwrap_or("")
                })
                .collect();
            names.sort_unstable();
            let expected = if last_n == Some(6) { &stored[stored.len() - 1..] } else { &stored[..] };
            assert_eq!(names, expected, "{label}, lastN {last_n:?}");
            let others = if last_n == Some(6) { 5 } else { 9 };
            assert_eq!(captured.levels.len(), others + expected.len(), "{label}, lastN {last_n:?}");
        }
    }
}

/// Two alike a holder has are two, though it recorded them at different times and
/// answers them on two pages.
#[tokio::test]
async fn two_alike_of_one_holder_on_two_pages_stay_two() {
    let written = |day: u32| created(modified(property(5, 7), day), day);
    let source = Holder::of((2..=10).map(written).collect()).paging(3);
    for last_n in [None, Some(30)] {
        let captured = captured(&json!({"timeproperty": "createdAt"}), last_n, &Holder::of(vec![]), slice::from_ref(&source)).await;
        assert_eq!(captured.levels.len(), 9, "lastN {last_n:?}");
        assert!(captured.passes > 1);
        assert_eq!(captured.branch_reads, 0, "nothing names an instance");
    }
}

/// Two alike of one source are two beside the one this broker holds as well, which is
/// either of them: what the source answers on a later page isn't the instance it
/// answered on the first, though the later one comes together with the one held here.
#[tokio::test]
async fn two_alike_of_one_source_are_two_beside_the_one_held_here() {
    let written = |day: u32| created(modified(property(5, 7), day), day);
    // The one held here comes with the source's second page, whichever way the pages run.
    for (last_n, held_on) in [(None, 20), (Some(30), 2)] {
        let here = Holder::of(vec![named(written(held_on), "x")]);
        for alike in [vec![9, 12], vec![9, 12, 15]] {
            let source = Holder::of(alike.iter().copied().map(written).collect()).paging(1);
            for over in ["createdAt", "modifiedAt"] {
                let captured = captured(&json!({"timeproperty": over}), last_n, &here, slice::from_ref(&source)).await;
                let label = format!("over {over}, lastN {last_n:?}");
                assert_eq!(captured.passes, alike.len(), "{label}");
                assert_eq!(captured.levels.len(), alike.len(), "{label}");
                let names = captured.levels.iter().filter_map(InstanceDocument::instance_id);
                assert_eq!(names.filter(|name| name.as_str().ends_with(":x")).count(), 1, "{label}");
            }
        }
    }
}

/// Clause 5.16.1.4 stores what the queries retrieved. What two of them retrieve is
/// one instance, named by its holder or not, two alike of one holder are two, and
/// a Scope event is one as well.
#[tokio::test]
async fn an_instance_two_queries_retrieve_is_stored_once() {
    let named_here = || (1..=20).map(|day| named(property(5, day), &day.to_string())).collect::<Vec<Value>>();
    let unnamed_there = others((1..=20).chain([12]));
    let whole = Asked {
        since: 1,
        members: &json!({}),
        last_n: None,
    };
    let rest = Asked { since: 10, ..whole };
    let last = Asked { last_n: Some(15), ..whole };
    for (label, here, source, stored) in [
        ("held here", Holder::of(named_here()).scoped(&[4, 12]), Holder::of(vec![]), 20),
        ("held by a source", Holder::of(vec![]), Holder::of(unnamed_there.clone()).scoped(&[4, 12]), 21),
        (
            "held by both",
            Holder::of(named_here()).scoped(&[4, 12]),
            Holder::of(unnamed_there.clone()).scoped(&[4, 12]),
            21,
        ),
    ] {
        for (page_here, page_there) in [(usize::MAX, usize::MAX), (6, 4)] {
            for (order, asked) in [
                ("the rest after", [whole, rest]),
                ("the rest before", [rest, whole]),
                ("the last after", [whole, last]),
                ("the last before", [last, whole]),
            ] {
                let captured = captured_by(&asked, &here.clone().paging(page_here), &[source.clone().paging(page_there)]).await;
                assert_eq!(captured.levels.len(), stored, "{label}, {order}, {page_here} at once here");
                let mut scopes = captured.scopes;
                scopes.sort_unstable();
                assert_eq!(scopes, [4, 12], "{label}, {order}, {page_here} at once here");
            }
        }
    }
}

/// `lastN` counts what its own query retrieves, whatever another query stored of
/// it before: the last 5 of the days up to 20 are the same after a query that
/// stored days 14 to 20.
#[tokio::test]
async fn the_last_instances_of_a_query_are_its_own() {
    let every_day = || Holder::of(others(1..=20)).paging(3);
    let members = json!({});
    let asked = |since: u32, last_n: Option<u32>| Asked {
        since,
        members: &members,
        last_n,
    };
    for (first, second, days) in [
        (asked(18, None), asked(1, Some(5)), 16..=20),
        (asked(12, None), asked(1, Some(5)), 12..=20),
        (asked(1, Some(5)), asked(18, None), 16..=20),
        (asked(1, Some(3)), asked(1, Some(5)), 16..=20),
    ] {
        for named_there in [false, true] {
            let source = if named_there {
                Holder::of((1..=20).map(|day| named(property(5, day), &day.to_string())).collect()).paging(3)
            } else {
                every_day()
            };
            let captured = captured_by(&[first, second], &Holder::of(vec![]), &[source]).await;
            let stored: Vec<u32> = captured.levels().into_iter().map(|(day, _)| day).collect();
            assert_eq!(stored, days.clone().collect::<Vec<u32>>(), "since {} and {}", first.since, second.since);
        }
    }
}

/// Of two versions two queries retrieve the current one stays, whichever query
/// comes first.
#[tokio::test]
async fn the_current_of_two_versions_two_queries_retrieve_stays() {
    let (older, current) = (named(property(1, 4), "x"), named(property(2, 14), "x"));
    let whole = json!({});
    let asked = |since: u32| Asked {
        since,
        members: &whole,
        last_n: None,
    };
    // Each query reaches one of the holders, as a query naming its registrations does.
    for (first, second) in [(&older, &current), (&current, &older)] {
        let branch = Arc::new(Mutex::new(BranchInstances::default()));
        let temporal = holding(Arc::clone(&branch));
        let params = query(&temporal, asked(1).members, None);
        let mut histories = BranchHistories::beside(MaterializedEntities::default(), Utc::now());
        let mut taken = Captured::default();
        for holder in [first, second] {
            let here = Holder::of(vec![holder.clone()]);
            let rig = Rig {
                params: &params,
                window: TimeInterval::After(at(1)),
                temporal: &temporal,
                branch: &branch,
                here: &here,
                captured: &mut taken,
            };
            histories = rig.capture(&[], histories).await;
        }
        let branch = branch.lock().expect("no test panics holding the branch");
        let stored: Vec<(u32, i64)> = branch.of(&identifier(1)).map(|(_, instance)| level(instance)).collect();
        assert_eq!(stored, [(14, 2)]);
    }
}

/// An instance one holder answers without its times and another with them is stored
/// with the answered ones, whichever query retrieves it first. Neither its
/// `createdAt` nor its `modifiedAt` is of the capture then.
#[tokio::test]
async fn an_instance_retrieved_with_and_without_its_times_is_stored_with_them() {
    // Two versions are one instance by the identifier alone.
    let alike = property(3, 7);
    let (older, x) = (named(property(1, 7), "x"), named(property(3, 7), "x"));
    for (label, without, with) in [("unnamed", &alike, &alike), ("named", &x, &x), ("two versions", &older, &x)] {
        let with = &modified(created(with.clone(), 8), 9);
        for (first, second) in [(without, with), (with, without)] {
            let branch = Arc::new(Mutex::new(BranchInstances::default()));
            let temporal = holding(Arc::clone(&branch));
            let members = json!({});
            let params = query(&temporal, &members, None);
            let mut histories = BranchHistories::beside(MaterializedEntities::default(), Utc::now());
            let mut taken = Captured::default();
            for source in [first, second] {
                let rig = Rig {
                    params: &params,
                    window: TimeInterval::After(at(1)),
                    temporal: &temporal,
                    branch: &branch,
                    here: &Holder::of(vec![]),
                    captured: &mut taken,
                };
                histories = rig.capture(&[Holder::of(vec![source.clone()])], histories).await;
            }
            let branch = branch.lock().expect("no test panics holding the branch");
            let stored: Vec<_> = branch
                .of(&identifier(1))
                .map(|(_, instance)| {
                    let times = [instance.created_at(), instance.modified_at()].map(|instant| instant.map(|instant| instant.get().day()));
                    (level(instance).1, times)
                })
                .collect();
            assert_eq!(stored, [(3, [Some(8), Some(9)])], "{label}");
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
                let captured = captured(&json!({}), last_n, &here, slice::from_ref(&source)).await;
                let label = format!("{without_levels:?}, lastN {last_n:?}, set on day {scoped_on}, levels on {held_here} and {held_there}");
                assert!(captured.passes > 1, "{label}");
                assert_eq!(captured.scopes, [scoped_on], "{label}");
            }
        }
    }
}

/// Clause 4.5.2.2: an `instanceId` names one instance, so of two this broker holds
/// under one the more current is stored (clause 4.5.5.3), whether they stand on one
/// page or on two, whichever way the pages run and whatever they follow.
#[tokio::test]
async fn of_two_instances_held_here_under_one_id_the_more_current_is_stored() {
    let recorded = |level: Value, day: u32| modified(created(level, day), day);
    let filling = || (4..=9).map(|day| recorded(property(5, day), day));
    let older = |day: u32| recorded(named(property(1, 3), "x"), day);
    let current = |day: u32| recorded(named(property(2, 12), "x"), day);
    for timeproperty in ["observedAt", "createdAt", "modifiedAt"] {
        let members = json!({"timeproperty": timeproperty});
        for (recorded_first, twice) in [("older", [older(3), current(12)]), ("current", [current(3), older(12)])] {
            let here = Holder::of(filling().chain(twice).collect());
            for last_n in [None, Some(30)] {
                let asked = Asked {
                    since: 1,
                    members: &members,
                    last_n,
                };
                for (label, here, times) in [
                    ("one page", here.clone(), 1),
                    ("one page, two queries", here.clone(), 2),
                    ("several pages", here.clone().paging(3), 1),
                    ("several pages, two queries", here.clone().paging(3), 2),
                ] {
                    let captured = captured_by(&vec![asked; times], &here, &[]).await;
                    let label = format!("{label}, {timeproperty}, the {recorded_first} recorded first, lastN {last_n:?}");
                    assert_eq!(captured.shared(), [(12, 2)], "{label}");
                    assert_eq!(captured.levels.len(), 7, "{label}");
                }
            }
        }
    }
}

/// Clause 5.7.4.4 merges the holders' instances first and keeps the named datasets
/// afterwards. Of an instance whose more current version is in another dataset the
/// capture stores none, and of one whose more current version is in the named dataset
/// that one, on whichever pages the two stand, whatever the pages follow.
#[tokio::test]
async fn a_version_in_another_dataset_replaces_an_older_one_of_the_named_dataset() {
    let within = |mut level: Value, dataset: &str| {
        level["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": format!("urn:ngsi-ld:Dataset:{dataset}")}]);
        level
    };
    let shared = |value: i64, day: u32, recorded: u32, dataset: &str| within(modified(created(named(property(value, day), "x"), recorded), recorded), dataset);
    let filling = || (4..=11).map(|day| within(modified(created(property(5, day), day), day), "a"));
    for timeproperty in ["observedAt", "createdAt", "modifiedAt"] {
        let members = json!({"timeproperty": timeproperty, "datasetId": ["urn:ngsi-ld:Dataset:a"]});
        // The value, the day observed and the day recorded of the version in each dataset.
        for (label, here, there, kept) in [
            ("the other observed later", (1, 3, 3), (2, 12, 12), vec![]),
            ("the other observed later, recorded before", (1, 3, 12), (2, 12, 3), vec![]),
            ("the named observed later", (1, 12, 12), (2, 3, 3), vec![(12, 1)]),
            ("the named observed later, recorded before", (1, 12, 3), (2, 3, 12), vec![(12, 1)]),
        ] {
            let mut levels: Vec<Value> = filling().collect();
            levels.push(shared(here.0, here.1, here.2, "a"));
            let source = Holder::of(vec![shared(there.0, there.1, there.2, "b")]);
            for last_n in [None, Some(30)] {
                for paging in [usize::MAX, 3, 1] {
                    let captured = captured(&members, last_n, &Holder::of(levels.clone()).paging(paging), slice::from_ref(&source)).await;
                    let label = format!("{label}, {timeproperty}, lastN {last_n:?}, pages of {paging}");
                    assert_eq!(captured.shared(), kept, "{label}");
                    assert_eq!(captured.levels.len(), 8 + kept.len(), "{label}");
                }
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
            let asked = Asked {
                since: window,
                members: &json!({}),
                last_n,
            };
            let captured = captured_by(&[asked], &here, slice::from_ref(&source)).await;
            assert_eq!(captured.scopes, kept, "{label}, lastN {last_n:?}");
            assert!(captured.passes > 1);
        }
    }
}

/// Clauses 4.18, 5.7.4.4 and 5.16.1.4: this broker has no level of the vehicle in the
/// window, so no page reads its part of it. Its Scope is the vehicle's all the same, and
/// the latest set by the opening is in force, whichever holder set it and in whichever
/// pass a source answers its own. One statement reads it, once the sources are read.
#[tokio::test]
async fn the_scope_held_here_joins_the_levels_a_source_alone_has() {
    let here = |scopes: &[u32]| Holder {
        without_levels: WithoutLevels::LeftOut,
        ..Holder::of(others([1])).scoped(scopes)
    };
    for (held_here, held_there, kept) in [
        (vec![2], vec![], vec![2]),
        (vec![3], vec![2], vec![3]),
        (vec![2], vec![3], vec![3]),
        (vec![2], vec![3, 7], vec![3, 7]),
        (vec![2, 8], vec![3], vec![3, 8]),
        (vec![], vec![2], vec![2]),
    ] {
        for (label, last_n, sources) in [
            ("one answer", None, vec![Holder::of(others(5..=12)).scoped(&held_there)]),
            ("one answer, lastN", Some(30), vec![Holder::of(others(5..=12)).scoped(&held_there)]),
            ("several passes", None, vec![Holder::of(others(5..=12)).scoped(&held_there).paging(3)]),
            (
                "several passes, lastN",
                Some(30),
                vec![Holder::of(others(5..=12)).scoped(&held_there).paging(3)],
            ),
        ] {
            let asked = Asked {
                since: 4,
                members: &json!({}),
                last_n,
            };
            let captured = captured_by(&[asked], &here(&held_here), &sources).await;
            assert_eq!(captured.scopes, kept, "{held_here:?} here, {held_there:?} there, {label}");
            assert_eq!(captured.levels.len(), 8, "{held_here:?} here, {held_there:?} there, {label}");
            assert_eq!(captured.scope_reads, 1, "{label}");
            assert_eq!(captured.passes > 1, sources[0].page != usize::MAX, "{label}");
            let twice = captured_by(&[asked, asked], &here(&held_here), &sources).await;
            assert_eq!(twice.scopes, kept, "two queries, {held_here:?} here, {held_there:?} there, {label}");
        }
    }
}

/// A second source names the vehicle in a later pass, once the levels of the first are
/// stored. No page stores a Scope held here that the later source ended.
#[tokio::test]
async fn the_scope_held_here_waits_for_the_one_of_a_later_pass() {
    for (held_here, held_there) in [(2, 3), (3, 2)] {
        let here = Holder {
            without_levels: WithoutLevels::LeftOut,
            ..Holder::of(others([1])).scoped(&[held_here])
        };
        let later = Holder {
            without_levels: WithoutLevels::LeftOut,
            ..Holder::of(others([12])).scoped(&[held_there]).beside_another(5..=11).paging(3)
        };
        let asked = Asked {
            since: 4,
            members: &json!({}),
            last_n: None,
        };
        let captured = captured_by(&[asked], &here, &[Holder::of(others(5..=11)).paging(3), later]).await;
        assert_eq!((captured.scopes, captured.levels.len()), (vec![3], 8), "{held_here} here, {held_there} there");
        assert!(captured.passes > 1 && captured.scope_reads == 1);
    }
}

/// The lists of the query say whether the Snapshot holds the Scope, which can be the
/// one member they keep. Of a `scopeQ` each holder judges its own Scope, so the one
/// held here isn't stored with what a source selected by another.
#[tokio::test]
async fn the_scope_held_here_joins_where_the_query_has_a_use_for_it() {
    let here = Holder {
        without_levels: WithoutLevels::LeftOut,
        ..Holder::of(others([1])).scoped(&[2])
    };
    for (members, levels, scopes) in [
        (json!({"attrs": [LEVEL]}), 8, vec![]),
        (json!({"pick": ["id", LEVEL]}), 8, vec![]),
        (json!({"omit": ["scope"]}), 8, vec![]),
        (json!({"scopeQ": "/b"}), 8, vec![]),
        (json!({"pick": ["scope"]}), 0, vec![2]),
        (json!({"pick": ["id", LEVEL, "scope"]}), 8, vec![2]),
    ] {
        for page in [usize::MAX, 3] {
            let asked = Asked {
                since: 4,
                members: &members,
                last_n: None,
            };
            let source = Holder::of(others(5..=12)).paging(page);
            let captured = captured_by(&[asked], &here, slice::from_ref(&source)).await;
            assert_eq!((captured.levels.len(), captured.scopes), (levels, scopes.clone()), "{members}, {page} at once");
            assert_eq!(captured.scope_reads, usize::from(!scopes.is_empty()), "{members}, {page} at once");
        }
    }
}

/// What the capture reads and holds grows with the pages, not with the passes
/// times the history: this broker's part is read once and one page more in each
/// pass, and of what a source answered no more than a page waits.
#[tokio::test]
async fn a_capture_in_passes_reads_the_part_held_here_once() {
    let of_every_day = |page: usize| Holder::of((1..=30).map(|day| named(property(5, day), &day.to_string())).collect()).paging(page);
    let captured = captured(&json!({}), None, &of_every_day(5), &[of_every_day(2), of_every_day(6)]).await;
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
    let captured = captured(&json!({}), None, &here, slice::from_ref(&source)).await;
    assert_eq!(
        (captured.passes, captured.local_reads, captured.most_waiting, captured.branch_reads),
        (1, 4, 0, 0)
    );
    assert_eq!(captured.scopes, [3, 6]);
    assert_eq!(captured.shared(), [(25, 2)]);
}
