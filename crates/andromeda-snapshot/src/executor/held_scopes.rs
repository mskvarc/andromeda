//! The Scope histories of the entities of a capture that stores its window in
//! stretches (clauses 4.18, 5.7.4.4 and 5.16.1.4).
//!
//! A Scope has no position on the time axis: every holder answers all it has of
//! an entity's with the first page that names the entity. A capture that stored
//! it with a stretch would store it wrong. An event carries no `instanceId`
//! (clause 4.5.6), so one another holder answers in a later pass would be stored
//! beside the same event stored before, and an event another holder's ended
//! before the window opens could not be taken back. A Scope alone is no data in
//! the window either, so the part of a source whose first instance lies past the
//! first pass would lose the one it had set before.
//!
//! The Scopes are therefore held apart, by entity and holder, until every source
//! is read to the end of the window, and merged once. An entity a source left out
//! of its first pages comes with the Scope of the rest of the window, and its
//! source is asked for the whole of it before. What is held is no more
//! than each holder answers of an entity on one page. Where the sources answered
//! the whole window at once, only the entities whose part held here takes
//! several pages are stored in stretches, and their Scopes are held until the
//! last of those pages.
//!
//! An entity a source answered without a Scope is held too, with its types: this
//! broker can have the Scope of it, which joins with the others.

use crate::executor::{scopes_held_here::PageScopes, source_parts::as_answer};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    registration::forwarding_mode::ForwardingMode,
    temporal::{
        temporal_document::{MergeMode, TemporalDocument, window_standing::WindowStanding},
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::temporal::{emptied_entity::EmptiedEntity, window::TemporalWindow};
use indexmap::IndexMap;
use std::{collections::HashSet, mem};

/// Whether a source has data of an entity in the window of the query, without
/// which the entity it answered joins no other part (clause 5.7.4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceData {
    /// It answered an instance.
    Answered,
    /// It answered the Scope alone so far.
    None,
}

/// The Scope history one source answered of one entity.
#[derive(Debug)]
struct AnsweredScope {
    /// The registration it came by.
    registration: Option<Identifier>,
    /// The mode of that registration, which says how it joins the others (clause
    /// 4.3.6.2).
    mode: ForwardingMode,
    /// The history, as an evolution of the entity holding nothing else, and none of it
    /// where the source answered no Scope.
    scope: TemporalDocument,
    /// Whether the source has data of the entity beside it.
    data: SourceData,
}

/// The Scope histories of one entity, by holder.
#[derive(Debug, Default)]
struct EntityScopes {
    /// The one this broker holds, as an evolution holding nothing else.
    held_here: Option<TemporalDocument>,
    /// The ones the sources answered.
    answered: Vec<AnsweredScope>,
}

/// The Scope histories of a page of entities, as the merge reads them.
pub(super) struct ScopeParts {
    /// The ones this broker holds.
    pub(super) held_here: Vec<TemporalHistory>,
    /// The ones of the sources whose part of the entity joins.
    pub(super) answered: Vec<ForwardedTemporalEntities>,
}

impl ScopeParts {
    /// The entities a holder has a Scope of.
    pub(super) fn with_a_scope(&self) -> HashSet<Identifier> {
        let answered = self.answered.iter().flat_map(|answer| &answer.entities);
        let scoped = self.held_here.iter().chain(answered).filter(|part| part.instance_count() > 0);
        scoped.filter_map(TemporalHistory::id).cloned().collect() // clone: the identifiers outlive the parts, which the merge takes
    }
}

/// Where the Scopes of the entities are while their instances are stored.
#[derive(Debug, Default)]
pub(super) enum ScopeKeeping {
    /// With the instances: one page holds every part of an entity whole.
    #[default]
    WithInstances,
    /// Apart for the page of entities being captured, whose instances several
    /// pages store.
    ApartForPage(HeldScopes),
    /// Apart until every source is read to the end of the window.
    ApartForCapture(HeldScopes),
}

impl ScopeKeeping {
    /// The Scopes held apart, `None` where they stay with the instances.
    pub(super) const fn apart(&mut self) -> Option<&mut HeldScopes> {
        match self {
            ScopeKeeping::WithInstances => None,
            ScopeKeeping::ApartForPage(scopes) | ScopeKeeping::ApartForCapture(scopes) => Some(scopes),
        }
    }

    /// Whether the page that is stored next stores the Scopes of its entities.
    pub(super) const fn of_a_page(&self) -> PageScopes {
        match self {
            ScopeKeeping::WithInstances => PageScopes::Stored,
            ScopeKeeping::ApartForPage(_) | ScopeKeeping::ApartForCapture(_) => PageScopes::HeldApart,
        }
    }

    /// The entities a Scope is held apart of, or a source answered without one.
    pub(super) fn entities(&self) -> impl Iterator<Item = &Identifier> {
        let held = match self {
            ScopeKeeping::WithInstances => None,
            ScopeKeeping::ApartForPage(scopes) | ScopeKeeping::ApartForCapture(scopes) => Some(scopes),
        };
        held.into_iter().flat_map(HeldScopes::entities)
    }

    /// Take the Scopes held for the page of entities that is captured now, if
    /// they were.
    pub(super) fn take_of_page(&mut self) -> Option<HeldScopes> {
        match mem::take(self) {
            ScopeKeeping::ApartForPage(scopes) => Some(scopes),
            keeping @ (ScopeKeeping::WithInstances | ScopeKeeping::ApartForCapture(_)) => {
                *self = keeping;
                None
            }
        }
    }

    /// Take the Scopes held for the whole capture, if they were.
    pub(super) fn take_of_capture(&mut self) -> Option<HeldScopes> {
        match mem::take(self) {
            ScopeKeeping::ApartForCapture(scopes) => Some(scopes),
            keeping @ (ScopeKeeping::WithInstances | ScopeKeeping::ApartForPage(_)) => {
                *self = keeping;
                None
            }
        }
    }
}

/// The Scope histories held apart from the instances of their entities.
#[derive(Debug)]
pub(super) struct HeldScopes {
    /// The window of the query.
    window: TemporalWindow,
    /// The histories, by entity, in the order the entities were met.
    entities: IndexMap<Identifier, EntityScopes>,
}

impl HeldScopes {
    /// None yet, of a query over `window`.
    pub(super) fn new(window: TemporalWindow) -> HeldScopes {
        HeldScopes {
            window,
            entities: IndexMap::new(),
        }
    }

    /// The entities a Scope is held of, or a source answered without one.
    pub(super) fn entities(&self) -> impl Iterator<Item = &Identifier> {
        self.entities.keys()
    }

    /// Take the Scopes out of `histories`, read here, and leave out an entity
    /// that holds nothing else.
    pub(super) fn take_held_here(&mut self, histories: &mut Vec<TemporalHistory>) {
        for scope in histories.iter_mut().filter_map(scope_of) {
            if let Some(entity_id) = scope.id().cloned() {
                self.entities.entry(entity_id).or_default().held_here.get_or_insert(scope);
            }
        }
        histories.retain(|history| history.id().is_some());
    }

    /// Take the Scopes out of `answers`, one pass of the sources, and leave out
    /// an entity a source answered nothing else of.
    pub(super) fn take_answered(&mut self, answers: &mut [ForwardedTemporalEntities]) {
        for answer in answers {
            for history in &mut answer.entities {
                self.take_part(answer.registration_id.as_ref(), answer.mode, history);
            }
            answer.entities.retain(|history| history.id().is_some());
        }
    }

    /// Take in the Scope of `history`, which the source of `registration`,
    /// registered in `mode`, answered over the whole window after what it answered
    /// over the rest of it. Every event of either is one the entity has.
    pub(super) fn complete(&mut self, registration: &Identifier, mode: ForwardingMode, mut history: TemporalHistory) {
        let data = self.data_of(&history);
        let Some(scope) = scope_of(&mut history) else {
            return;
        };
        let Some(entity_id) = scope.id().cloned() else {
            return;
        };
        let answered = &mut self.entities.entry(entity_id).or_default().answered;
        match answered.iter_mut().find(|part| part.registration.as_ref() == Some(registration)) {
            Some(known) => known.scope.merge(scope, MergeMode::SameHolder, self.window.timeproperty),
            None => answered.push(AnsweredScope {
                registration: Some(registration.clone()), // clone: the part names its source as every other does
                mode,
                scope,
                data,
            }),
        }
    }

    /// Whether `history`, which a source answered, holds data in the window.
    fn data_of(&self, history: &TemporalHistory) -> SourceData {
        let holds_data = history.instances().is_some_and(|document| {
            document
                .instances()
                .any(|(name, instance)| !name.is_scope() && instance.lies_within(self.window))
        });
        if holds_data { SourceData::Answered } else { SourceData::None }
    }

    /// [`HeldScopes::take_answered`] for `history`, answered through
    /// `registration` in `mode`.
    pub(super) fn take_part(&mut self, registration: Option<&Identifier>, mode: ForwardingMode, history: &mut TemporalHistory) {
        let scope = scope_of(history).or_else(|| history.instances().map(without_scope));
        let data = self.data_of(history);
        let Some(scope) = scope else {
            return;
        };
        // clone: the Scopes are held past the pass that names their entity
        let Some(entity_id) = scope.id().cloned() else {
            return;
        };
        let answered = &mut self.entities.entry(entity_id).or_default().answered;
        match answered.iter_mut().find(|part| part.registration.as_ref() == registration) {
            Some(known) => {
                if known.scope.instance_count() == 0 {
                    known.scope = scope;
                }
                if data == SourceData::Answered {
                    known.data = data;
                }
            }
            None => answered.push(AnsweredScope {
                registration: registration.cloned(), // clone: a later pass finds the source's Scope by its registration
                mode,
                scope,
                data,
            }),
        }
    }

    /// Take the Scopes held of the entities `entity_ids`, those of a source that
    /// has no data in the window of an entity only where `emptied` answers the
    /// entity all the same, or an event of the Scope lies in the window.
    pub(super) fn take(&mut self, entity_ids: &[Identifier], emptied: EmptiedEntity) -> ScopeParts {
        let mut parts = ScopeParts {
            held_here: Vec::new(),
            answered: Vec::new(),
        };
        for scopes in entity_ids.iter().filter_map(|entity_id| self.entities.swap_remove(entity_id)) {
            parts.held_here.extend(scopes.held_here.map(TemporalHistory::Instances));
            let joining = scopes.answered.into_iter().filter(|part| {
                part.data == SourceData::Answered || emptied == EmptiedEntity::Answered || part.scope.standing_in(self.window) == WindowStanding::Data
            });
            parts
                .answered
                .extend(joining.map(|part| as_answer(part.registration, part.mode, TemporalHistory::Instances(part.scope))));
        }
        parts
    }
}

/// The Scope history taken out of `history`, as an evolution of the same entity,
/// `None` where it holds none. One that held nothing else is left without its
/// identifier.
fn scope_of(history: &mut TemporalHistory) -> Option<TemporalDocument> {
    let TemporalHistory::Instances(document) = history else {
        return None;
    };
    let scoped = document.instances().any(|(name, _)| name.is_scope());
    scoped.then(|| document.split_instances(|name, _| name.is_scope()))
}

/// The entity `document` is of, holding nothing.
fn without_scope(document: &TemporalDocument) -> TemporalDocument {
    // clone: the entity is stored with its types where another holder has a Scope of it
    let entity = EntityDocument::new(document.id().cloned(), document.types().to_vec(), None, None, IndexMap::new());
    TemporalDocument::new(entity, document.system_times(), IndexMap::new())
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        held_scopes::HeldScopes,
        history_fixture::{answer, at, held, identifier, recorded, vehicle},
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::{
        registration::forwarding_mode::ForwardingMode,
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use andromeda_ngsi_ld_query::temporal::{
        emptied_entity::EmptiedEntity,
        window::{TemporalWindow, TimeInterval},
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    fn scopes() -> HeldScopes {
        let since = TimeInterval::After(at(3));
        HeldScopes::new(TemporalWindow::builder().interval(since).timeproperty(TimeProp::Observed).build())
    }

    /// What the source of registration `number` answers with `entities`.
    fn source(number: u32, entities: Vec<TemporalDocument>) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{number}").parse().expect("a valid identifier")),
            ..answer(entities)
        }
    }

    /// The entity each of `histories` is of, with how many levels and Scope
    /// events it holds.
    fn left(histories: &[TemporalHistory]) -> Vec<(Identifier, usize, usize)> {
        let documents = histories.iter().filter_map(TemporalHistory::instances);
        documents
            .map(|document| {
                let (days, events) = held(document);
                (document.id().expect("an identified entity").clone(), days.len(), events)
            })
            .collect()
    }

    /// The Scopes leave their entities, and an entity holding nothing else leaves
    /// with its own.
    #[test]
    fn the_scopes_are_taken_out_of_what_every_holder_has() {
        let mut scopes = scopes();
        let mut here = vec![
            TemporalHistory::Instances(vehicle(1, "Vehicle", &[4], true)),
            TemporalHistory::Instances(vehicle(2, "Vehicle", &[], true)),
            TemporalHistory::Instances(vehicle(3, "Vehicle", &[], false)),
        ];
        scopes.take_held_here(&mut here);
        assert_eq!(left(&here), [(identifier(1), 1, 0), (identifier(3), 0, 0)]);
        let mut answers = [source(1, vec![vehicle(4, "Vehicle", &[5], true), vehicle(5, "Vehicle", &[], true)])];
        scopes.take_answered(&mut answers);
        assert_eq!(left(&answers[0].entities), [(identifier(4), 1, 0)]);
        assert_eq!(
            scopes.entities().collect::<Vec<_>>(),
            [&identifier(1), &identifier(2), &identifier(4), &identifier(5)]
        );
        let parts = scopes.take(&[identifier(1), identifier(3)], EmptiedEntity::LeftOut);
        assert_eq!(left(&parts.held_here), [(identifier(1), 0, 1)]);
        assert_eq!(scopes.entities().count(), 3);
    }

    /// Clause 5.7.4.4: a source's entity without data in the window is no part of
    /// the result, unless the query answers one a step left without. The data can
    /// come in any pass, and of each source.
    #[test]
    fn the_scope_of_a_source_joins_once_it_has_data_in_the_window() {
        for (passes, emptied, joining) in [
            (vec![vec![(1, vec![])]], EmptiedEntity::LeftOut, 0),
            (vec![vec![(1, vec![])]], EmptiedEntity::Answered, 1),
            (vec![vec![(1, vec![2])]], EmptiedEntity::LeftOut, 0),
            (vec![vec![(1, vec![])], vec![(1, vec![5])]], EmptiedEntity::LeftOut, 1),
            (vec![vec![(1, vec![])], vec![(2, vec![5])]], EmptiedEntity::LeftOut, 1),
            (vec![vec![(1, vec![4]), (2, vec![])], vec![(2, vec![5])]], EmptiedEntity::LeftOut, 2),
        ] {
            let mut scopes = scopes();
            for pass in &passes {
                let answers = pass.iter().map(|(number, days)| source(*number, vec![vehicle(1, "Vehicle", days, true)]));
                scopes.take_answered(&mut answers.collect::<Vec<_>>());
            }
            let parts = scopes.take(&[identifier(1)], emptied);
            assert_eq!(parts.answered.len(), joining, "{passes:?}, {emptied:?}");
        }
    }

    /// Vehicle 1 in a Scope set on each of `scopes`, with a level on each of
    /// `levels`.
    fn scoped(scopes: &[u32], levels: &[u32]) -> TemporalDocument {
        let observed = |day: &u32| json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": format!("2024-01-{day:02}T00:00:00Z")}]);
        let property = |value: Value, day: &u32| {
            json!({
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}],
                "https://uri.etsi.org/ngsi-ld/observedAt": observed(day)
            })
        };
        let mut attributes = json!({});
        if !scopes.is_empty() {
            let events: Vec<Value> = scopes.iter().map(|day| property(json!(format!("/{day}")), day)).collect();
            attributes[properties::SCOPE.as_str()] = json!(events);
        }
        attributes["https://example.com/level"] = json!(levels.iter().map(|day| property(json!(day), day)).collect::<Vec<Value>>());
        recorded(1, &attributes)
    }

    /// Clause 4.18: every Scope in force in the window is the entity's, whichever
    /// of the two answers of its source has it. A source that counts the Scope to
    /// `lastN` answers the latest event alone, and one that answered none in the
    /// rest of the window may have had one before.
    #[test]
    fn the_scope_over_the_whole_window_completes_the_one_over_the_rest() {
        for (rest, whole, kept) in [
            (&[4, 6][..], &[2, 4, 6][..], &[2, 4, 6][..]),
            (&[4, 6], &[6], &[4, 6]),
            (&[], &[2, 4], &[2, 4]),
            (&[4], &[], &[4]),
        ] {
            let mut scopes = scopes();
            let mut answers = [source(1, vec![scoped(rest, &[9])])];
            scopes.take_answered(&mut answers);
            let registration = answers[0].registration_id.clone().expect("a registration");
            scopes.complete(&registration, ForwardingMode::Inclusive, TemporalHistory::Instances(scoped(whole, &[9])));
            let parts = scopes.take(&[identifier(1)], EmptiedEntity::LeftOut);
            let events: Vec<u32> = parts
                .answered
                .iter()
                .flat_map(|answer| &answer.entities)
                .filter_map(TemporalHistory::instances)
                .flat_map(|document| held(document).0)
                .collect();
            assert_eq!(events, kept, "{rest:?} beside {whole:?}");
        }
    }
}
