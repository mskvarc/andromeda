//! What the answers of the context sources say of the split Entities a request named
//! (clauses 4.3.6.3, 5.12 and 6.3.17).
//!
//! A request names the types of every target beside their identifiers, so an answer is
//! about each target by each of the types, whichever of them it was asked for by. One that
//! comes with a warning left something out without saying what, and one that failed says
//! nothing. A target asked for in vain is not asked for again by the types it is known
//! by, and nothing is known of the others.
//!
//! A request too long for a URL is sent in runs of its identifiers, each answered on its
//! own. Where no request could be written for a registration, one warning stands for all
//! its blocks.

use crate::port::{asked_block::AskedBlock, asked_part::AskedPart, split_target::SplitTarget};
use andromeda_federation::outcome::ForwardedEntities;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    registration::info::RegistrationInfo,
    registration_matching::registered_entities::{named_types, registered_ids},
};
use indexmap::IndexSet;
use std::{collections::HashSet, mem, sync::Arc};

/// What sources answered of the blocks they were asked by: one of some of its own, or
/// each that found nothing of all those left.
struct Gathered<'s, 't> {
    /// The blocks.
    blocks: Vec<&'s AskedBlock<'t>>,
    /// The parts it holds.
    entities: Vec<ReceivedState>,
    /// How far the answer goes.
    reach: AnswerReach,
}

/// One request a source was sent, and whom it named.
struct SentRequest<'s, 't> {
    /// The blocks it was made for, which name the same.
    blocks: Vec<&'s AskedBlock<'t>>,
    /// The targets it named.
    named: Vec<&'t SplitTarget>,
    /// The types it named.
    types: Arc<[EntityTypeName]>,
}

/// How far a request was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnswerReach {
    /// It says of every entity named whether the source holds a part of it.
    EveryTarget,
    /// It says so of the entities it holds alone: the source left some out, or did
    /// not answer.
    HeldAlone,
}

/// What the requests made for `asked`, the blocks of one read naming `targets`, came
/// to, each source's part of each target taken out of `answers`. `None` where the read
/// failed as a whole.
pub(crate) fn settled<'t>(mut asked: Vec<&AskedBlock<'t>>, targets: &[&'t SplitTarget], answers: Option<&mut [ForwardedEntities]>) -> Vec<AskedPart> {
    // An entry no registration leads to says that no source was asked.
    let was_sent = answers
        .as_ref()
        .is_some_and(|answers| answers.iter().all(|answer| answer.registration_id.is_some()));
    let mut gathered: Vec<Gathered<'_, 't>> = Vec::new();
    for answer in answers.into_iter().flatten() {
        let reach = if answer.warnings.is_empty() {
            AnswerReach::EveryTarget
        } else {
            AnswerReach::HeldAlone
        };
        let entities = mem::take(&mut answer.entities);
        match gathered.iter_mut().find(|known| known.is_of(answer)) {
            Some(known) => known.add(entities, reach),
            None => gathered.push(Gathered {
                blocks: asked.extract_if(.., |asked| asked.is_answered_by(answer)).collect(),
                entities,
                reach,
            }),
        }
    }
    // A source that answers that it found nothing leaves no entry.
    gathered.push(Gathered {
        blocks: asked,
        entities: Vec::new(),
        reach: if was_sent { AnswerReach::EveryTarget } else { AnswerReach::HeldAlone },
    });
    gathered.into_iter().flat_map(|answer| answer.settled(targets)).collect()
}

impl<'t> Gathered<'_, 't> {
    /// Whether `answer` is a further one to the same request.
    fn is_of(&self, answer: &ForwardedEntities) -> bool {
        self.blocks.first().is_some_and(|block| block.is_answered_by(answer))
    }

    /// Add a further run of the answer: `entities`, with how far it goes.
    fn add(&mut self, entities: Vec<ReceivedState>, reach: AnswerReach) {
        self.entities.extend(entities);
        if reach == AnswerReach::HeldAlone {
            self.reach = reach;
        }
    }

    /// What it says of each of `targets` its requests named.
    fn settled(mut self, targets: &[&'t SplitTarget]) -> Vec<AskedPart> {
        let mut parts = Vec::new();
        for request in SentRequest::made_for(self.blocks, targets) {
            request.settle(&mut self.entities, self.reach, &mut parts);
        }
        parts
    }
}

impl<'s, 't> SentRequest<'s, 't> {
    /// The requests made for `blocks`, those of one registration naming the same being
    /// one, of a read naming `targets`.
    fn made_for(blocks: Vec<&'s AskedBlock<'t>>, targets: &[&'t SplitTarget]) -> Vec<SentRequest<'s, 't>> {
        let mut requests: Vec<SentRequest<'s, 't>> = Vec::new();
        for block in blocks {
            let sent = block.as_sent();
            let ids: HashSet<&Identifier> = registered_ids(sent, targets.iter().map(|target| &target.id)).collect();
            let named: Vec<&SplitTarget> = targets.iter().copied().filter(|target| ids.contains(&target.id)).collect();
            let types: IndexSet<&EntityTypeName> = named_types(sent, targets.iter().flat_map(|target| &target.types)).collect();
            let names_same = |known: &SentRequest<'s, 't>| {
                let of_one_source = known.blocks.first().is_some_and(|first| first.registration == block.registration);
                let ids = known.named.iter().map(|target| &target.id);
                of_one_source && ids.eq(named.iter().map(|target| &target.id)) && known.types.iter().eq(types.iter().copied())
            };
            match requests.iter_mut().find(|known| names_same(known)) {
                Some(known) => known.blocks.push(block),
                None => requests.push(SentRequest {
                    blocks: vec![block],
                    named,
                    types: types.into_iter().cloned().collect(), // clone: the answer outlives the targets it is about
                }),
            }
        }
        requests
    }

    /// Add to `parts` what an answer that goes as far as `reach` says of each target
    /// named, its part taken out of `entities`.
    fn settle(self, entities: &mut Vec<ReceivedState>, reach: AnswerReach, parts: &mut Vec<AskedPart>) {
        let Some(first) = self.blocks.first() else {
            return;
        };
        let information: Arc<[RegistrationInfo]> = self.blocks.iter().map(|asked| asked.block.clone()).collect(); // clone: the target remembers who was asked for it
        let is_due = |target: &SplitTarget| self.blocks.iter().any(|block| block.is_for(target));
        // A part answered once stands, also where a request shared with another
        // registration names its target again.
        let is_answered = |target: &SplitTarget| self.blocks.iter().any(|block| target.has_part_at(&block.registration, &block.block));
        for target in self.named.iter().filter(|target| is_due(target) || !is_answered(target)) {
            let asked = |types: &Arc<[EntityTypeName]>, state: Option<ReceivedState>| AskedPart {
                id: target.id.clone(),                    // clone: the answer outlives the targets it is about
                registration: first.registration.clone(), // clone: every target of the request remembers the registration
                mode: first.mode,
                information: Arc::clone(&information),
                types: Arc::clone(types),
                state,
            };
            let held: Vec<ReceivedState> = entities.extract_if(.., |received| *received.state.id() == target.id).collect();
            match reach {
                AnswerReach::EveryTarget if held.is_empty() => parts.push(asked(&self.types, None)),
                AnswerReach::HeldAlone if held.is_empty() && is_due(target) => parts.push(asked(&target.types.as_slice().into(), None)),
                AnswerReach::EveryTarget | AnswerReach::HeldAlone => parts.extend(held.into_iter().map(|part| asked(&self.types, Some(part)))),
            }
        }
    }
}
