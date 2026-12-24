//! Reading what the Context Sources answer a captured temporal query to the
//! end of its window (clauses 5.16.1.4 and 6.3.10).
//!
//! A source pages its answer in two dimensions: its entities, by the next page
//! it names or the offset the capture asks for, and the instances of each, which
//! a partial answer cuts at the instant its `Content-Range` ends at. One page of
//! entities cannot be asked again over the rest of the window: clause 5.7.4.4
//! removes from the result every entity with no instance in the interval, so the
//! same offset over a later window names other entities. The sources are walked
//! in passes instead: once every page of a pass is read, the next pass walks them
//! again from the first page, over the rest of the window past the cut any
//! partial answer of the pass reached least far, until a pass holds no partial
//! answer.
//!
//! Without `lastN` an answer runs forwards: a partial one holds every instance
//! at or before its cut of each attribute it renders, and the next pass opens
//! at the earliest cut of the pass. With `lastN` it runs backwards (clause
//! 6.3.10): a partial one holds every instance at or after its cut, the least
//! recent instant it answered, and the next pass asks the same `lastN` over the
//! window ending at the latest cut of the pass. A complete answer holds every
//! instance of the window. What each registration answered for each entity and
//! attribute is remembered, so a later pass keeps only the instances past it;
//! under `lastN`, each stream of what a registration answered keeps only the
//! most recent instances it still lacks to reach `lastN`. An entity a partial
//! answer left out, every instance of which lies past the cut, is kept whole on
//! the pass that reaches it. The Scope of an entity has no position on the
//! requested axis and travels whole on every page (clause 4.18), so it is kept
//! once. It is whole for the window asked: of an entity a later pass answers
//! first, the walk remembers that it holds a part.
//!
//! A source whose answers lead no further has failed: what it answered stands, it is
//! asked no further, and its cut bounds no pass.
//!
//! A partial answer whose `Content-Range` is missing or cannot be read names
//! no instant the rest of its window can be asked from, so no pass can read
//! it to the end, and the walk refuses it on whichever page or pass it comes.

use crate::executor::{
    instance_walk::{WalkRefusal, rest_of_window},
    last_n_tally::LastNTally,
    settled_stretch::SettledStretch,
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    partial_page::PartialPage,
    source_progress::{ResumedPass, SourceProgress, WindowReading},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, Utc};
use indexmap::IndexSet;
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

/// How much of one attribute of one source entity a pass kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Every instance on the side of the instant a partial answer holds: at
    /// or before it forwards, at or after it backwards.
    Cut(DateTime<Utc>),
    /// Every instance of the window.
    Whole,
}

impl Reach {
    /// The further of this reach and `other` in `direction`.
    fn further(self, other: Reach, direction: PageDirection) -> Reach {
        match (self, other) {
            (Reach::Whole, _) | (_, Reach::Whole) => Reach::Whole,
            (Reach::Cut(held), Reach::Cut(cut)) if direction.nearer(held, cut) == held => Reach::Cut(cut),
            (Reach::Cut(held), Reach::Cut(_)) => Reach::Cut(held),
        }
    }
}

/// The pass a registration first answered an entity in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstMet {
    /// The first one, over the whole window.
    OverTheWindow,
    /// A later one, over the rest of it.
    OverTheRest,
}

/// How far one entity was answered.
#[derive(Debug)]
struct EntityReach {
    /// The pass that first answered it.
    first_met: FirstMet,
    /// How far each attribute was answered.
    attributes: Vec<(AttributeName, Reach)>,
}

/// What one registration answered of the entities it holds, attribute by
/// attribute, and under `lastN` how many instances of each stream it kept.
#[derive(Debug)]
struct Answered {
    /// How far each entity was answered.
    reached: HashMap<Identifier, EntityReach>,
    /// The instances kept of each stream under the query's `lastN`; `None`
    /// when the query asks for no `lastN`.
    tally: Option<LastNTally>,
    /// Whether its answers lead on.
    progress: SourceProgress,
}

/// How far the sources' answers to one captured temporal query have been read.
#[derive(Debug)]
pub(crate) struct SourceInstanceWalk {
    /// The window the current pass asks the sources over.
    interval: TimeInterval,
    /// The temporal property the window applies to.
    timeproperty: TimeProp,
    /// The direction a partial answer runs in: backwards under the query's
    /// `lastN`, forwards without one (clause 6.3.10).
    direction: PageDirection,
    /// The cut of the current pass reached least far; `None` while every
    /// answer of the pass is complete.
    pass_cut: Option<DateTime<Utc>>,
    /// The instant the current pass resumed at; `None` on the first pass.
    resumed_at: Option<DateTime<Utc>>,
    /// What each registration answered.
    answered: HashMap<Identifier, Answered>,
    /// The registrations no later pass asks.
    stopped: Vec<Identifier>,
    /// Those of them whose source leads no further.
    repeating: HashSet<Identifier>,
}

impl SourceInstanceWalk {
    /// A walk of the sources over `interval`, positioned on `timeproperty`,
    /// for a query asking for `last_n` instances, if any.
    pub(crate) fn new(interval: TimeInterval, timeproperty: TimeProp, last_n: Option<NonZeroU32>) -> SourceInstanceWalk {
        SourceInstanceWalk {
            interval,
            timeproperty,
            direction: last_n.map_or(PageDirection::Forward, |requested| PageDirection::Backward { requested }),
            pass_cut: None,
            resumed_at: None,
            answered: HashMap::new(),
            stopped: Vec::new(),
            repeating: HashSet::new(),
        }
    }

    /// The entities each registration first answered in a pass over the rest of the
    /// window. A source answers the Scope of an entity as far as the window it is
    /// asked reaches, so of these it answered a part.
    pub(super) fn met_late(&self) -> impl Iterator<Item = (&Identifier, Vec<Identifier>)> {
        self.answered.iter().filter_map(|(registration, answered)| {
            let late = answered.reached.iter().filter(|(_, reach)| reach.first_met == FirstMet::OverTheRest);
            // clone: the entities are named in a request of their own
            let late: Vec<Identifier> = late.map(|(entity_id, _)| entity_id.clone()).collect();
            (!late.is_empty() && !self.repeating.contains(registration)).then_some((registration, late))
        })
    }

    /// The registrations asked no further.
    pub(crate) fn stopped(&self) -> &[Identifier] {
        &self.stopped
    }

    /// The registrations whose source cut its answer to the last pass short, and so has
    /// more of the window.
    pub(super) fn cut_short(&self) -> impl Iterator<Item = &Identifier> {
        let cut_short = self.answered.iter().filter(|(_, answered)| answered.progress.is_cut_short());
        cut_short.map(|(registration, _)| registration)
    }

    /// The direction a partial answer runs in.
    pub(super) const fn direction(&self) -> PageDirection {
        self.direction
    }

    /// Ask the registrations `repeating`, whose source repeated a page, no further.
    pub(crate) fn stop_asking(&mut self, repeating: Vec<Identifier>) {
        self.repeating.extend(repeating.iter().cloned()); // clone: the registrations are listed with every other stopped one
        self.stopped.extend(repeating);
    }

    /// Ask `registrations` no further: `read_out` read them to the end of the
    /// window.
    pub(super) fn take_over(&mut self, registrations: &[Identifier], read_out: SourceInstanceWalk) {
        self.stopped.extend_from_slice(registrations);
        self.repeating.extend(read_out.repeating);
        self.answered.extend(read_out.answered);
    }

    /// Leave out of `answers`, everything the sources answered the current pass, what
    /// an earlier page captured of each entity, the instances a stream holds past the
    /// query's `lastN`, and an entity such a page captured that the page holds nothing
    /// new of, then remember what each answer holds. The registrations whose source
    /// leads no further are asked no more, and their first answer is given the warning
    /// that reports it.
    ///
    /// Every answer is one [`refuse_unpositioned`] admitted: each partial page
    /// of it names the instant it was cut at.
    pub(crate) fn trim(&mut self, answers: &mut [ForwardedTemporalEntities]) {
        let resumed = self.resumed_at.map(|at| ResumedPass { at, direction: self.direction });
        let disregarding: HashSet<Identifier> = answers
            .iter()
            .filter(|answer| {
                resumed.is_some_and(|resumed| resumed.window_reading(axis_instants(&answer.entities, self.timeproperty)) == WindowReading::Disregarded)
            })
            .filter_map(|answer| answer.registration_id.clone()) // clone: the answers change while they are settled
            .collect();
        for answer in answers.iter_mut() {
            let cut = answer.nearest_range_end(self.direction);
            self.trim_answer(answer.registration_id.as_ref(), &mut answer.entities, cut);
        }
        let registrations: IndexSet<Identifier> = answers.iter().filter_map(|answer| answer.registration_id.clone()).collect(); // clone: the answers take a warning while their registrations are gone through
        for registration in registrations {
            let mut answered = answers.iter_mut().filter(|answer| answer.registration_id.as_ref() == Some(&registration));
            let Some(first) = answered.next() else {
                continue;
            };
            let cuts = first.nearest_range_end(self.direction).into_iter();
            let cut = cuts
                .chain(answered.filter_map(|answer| answer.nearest_range_end(self.direction)))
                .reduce(|left, right| self.direction.nearer(left, right));
            let window = if disregarding.contains(&registration) {
                WindowReading::Disregarded
            } else {
                WindowReading::Honoured
            };
            let progress = self.answered.get_mut(&registration).map(|answered| &mut answered.progress);
            let end = progress.and_then(|progress| progress.end_of(&registration, resumed, cut, window));
            if let Some(warning) = end.filter(|_| !self.repeating.contains(&registration)) {
                first.warnings.push(warning);
                self.stop_asking(vec![registration]);
            }
        }
        for answer in answers {
            self.bound(answer.registration_id.as_ref(), answer.nearest_range_end(self.direction));
        }
    }

    /// Leave out of the `entities` one `registration` answered, cut at `cut` when the
    /// answer is partial, what [`SourceInstanceWalk::trim`] does.
    fn trim_answer(&mut self, registration: Option<&Identifier>, entities: &mut Vec<TemporalHistory>, cut: Option<DateTime<Utc>>) {
        let direction = self.direction;
        let Some(registration) = registration else {
            return;
        };
        let reach = cut.map_or(Reach::Whole, Reach::Cut);
        let timeproperty = self.timeproperty;
        let first_met = if self.resumed_at.is_some() {
            FirstMet::OverTheRest
        } else {
            FirstMet::OverTheWindow
        };
        // clone: the walk remembers the registration past its answer
        let answered = self.answered.entry(registration.clone()).or_insert_with(|| Answered {
            reached: HashMap::new(),
            tally: requested_last_n(direction).map(LastNTally::new),
            progress: SourceProgress::default(),
        });
        entities.retain_mut(|history| match history {
            TemporalHistory::Instances(document) => answered.keep_unreached(document, (reach, first_met), timeproperty, direction),
            TemporalHistory::Aggregates(_) => true,
        });
    }

    /// Bound the current pass by `cut`, where an answer of `registration` was cut
    /// short. Nothing more is asked of a source that leads no further, so nothing
    /// waits for it.
    fn bound(&mut self, registration: Option<&Identifier>, cut: Option<DateTime<Utc>>) {
        let direction = self.direction;
        let bounding = cut.filter(|_| registration.is_none_or(|registration| !self.repeating.contains(registration)));
        self.pass_cut = self.pass_cut.into_iter().chain(bounding).reduce(|left, right| direction.nearer(left, right));
    }

    /// What the current pass settles: the window as far as every answer of it
    /// reaches.
    pub(super) const fn settled(&self) -> SettledStretch {
        SettledStretch::read_to(self.direction, self.pass_cut, self.timeproperty)
    }

    /// End the current pass: the window the next one reads, or `None` when
    /// every answer of the pass was complete, or of a source that leads no further,
    /// or no instant of the window is left past its cut.
    pub(crate) fn next_pass(&mut self) -> Option<TimeInterval> {
        let cut = self.pass_cut.take()?;
        self.resumed_at = Some(cut);
        self.interval = rest_of_window(self.direction, self.interval, cut)?;
        Some(self.interval)
    }
}

/// Refuse a page of source answers one of which was cut short at no readable
/// range: it names no instant the rest of its window can be asked from.
///
/// # Errors
///
/// Returns [`WalkRefusal::Unpositioned`] for such an answer.
pub(crate) fn refuse_unpositioned(answers: &[ForwardedTemporalEntities]) -> Result<(), WalkRefusal> {
    if answers.iter().flat_map(|answer| &answer.partial_pages).any(PartialPage::is_unranged) {
        return Err(WalkRefusal::Unpositioned);
    }
    Ok(())
}

/// The instants on `timeproperty` of what `entities` hold, the Scope history aside.
fn axis_instants(entities: &[TemporalHistory], timeproperty: TimeProp) -> impl Iterator<Item = DateTime<Utc>> {
    entities
        .iter()
        .filter_map(TemporalHistory::instances)
        .flat_map(TemporalDocument::axis_instances)
        .filter_map(move |(_, instance)| instance.instant_on(timeproperty))
}

/// The `lastN` a walk in `direction` reads, if any.
const fn requested_last_n(direction: PageDirection) -> Option<NonZeroU32> {
    match direction {
        PageDirection::Forward => None,
        PageDirection::Backward { requested } => Some(requested),
    }
}

impl Answered {
    /// Leave out of `document` the instances this registration already
    /// answered, and under `lastN` those a stream holds past it, and say
    /// whether anything of it is still to store; then record what it holds as
    /// answered up to `reach`, by a pass that meets an entity as `first_met` says.
    fn keep_unreached(
        &mut self,
        document: &mut TemporalDocument,
        (reach, first_met): (Reach, FirstMet),
        timeproperty: TimeProp,
        direction: PageDirection,
    ) -> bool {
        let held = document.id().and_then(|id| self.reached.get(id));
        let known = held.is_some();
        if let Some(EntityReach { attributes, .. }) = held {
            document.retain_instances(|name, instance| match reach_of(attributes, name) {
                None => true,
                Some(Reach::Whole) => false,
                Some(Reach::Cut(cut)) => instance.instant_on(timeproperty).is_some_and(|instant| !direction.holds(cut, instant)),
            });
            if document.instance_count() == 0 {
                return false;
            }
        }
        self.progress.bring(document.axis_instances().count());
        if let Some(id) = document.id() {
            if let Some(held) = self.reached.get_mut(id) {
                record_reach(&mut held.attributes, document, reach, direction);
            } else {
                let mut attributes = Vec::new();
                record_reach(&mut attributes, document, reach, direction);
                // clone: the walk remembers the entity past the answer it came in
                self.reached.insert(id.clone(), EntityReach { first_met, attributes });
            }
        }
        if let Some(tally) = &mut self.tally {
            tally.keep_lacking(document, timeproperty);
        }
        !known || document.instance_count() > 0
    }
}

/// How much of `name` was kept, if any of it was.
fn reach_of(attributes: &[(AttributeName, Reach)], name: &AttributeName) -> Option<Reach> {
    attributes.iter().find(|(held, _)| held == name).map(|(_, reach)| *reach)
}

/// Raise to `reach` what `attributes` records of every attribute `document`
/// holds an instance of; its Scope is kept whole.
///
/// An attribute whose every answered instance was left out keeps the reach it
/// had: the answer holds every instance up to its cut, so none lies between.
fn record_reach(attributes: &mut Vec<(AttributeName, Reach)>, document: &TemporalDocument, reach: Reach, direction: PageDirection) {
    for (name, member) in document.entity().attributes() {
        if member.instances().is_empty() {
            continue;
        }
        let reach = if name.is_scope() { Reach::Whole } else { reach };
        match attributes.iter_mut().find(|(held, _)| held == name) {
            Some((_, held)) => *held = held.further(reach, direction),
            // clone: the walk remembers the attribute past the answer it came in
            None => attributes.push((name.clone(), reach)),
        }
    }
}

#[cfg(test)]
mod tests;
