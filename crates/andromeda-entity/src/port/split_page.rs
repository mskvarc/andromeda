//! What the context sources are asked of a page of split Entities, and which
//! parts of their answers are the targets' own (clauses 4.3.6.2, 4.3.6.3 and
//! 5.12).
//!
//! One request to a source names every target of the page a block of its
//! registration covers, and the types of them all, so the source also answers a
//! target by the type of another. What it answers is kept where the block the
//! request was narrowed to registers the target by a type of its own: a target
//! ends up with the parts it would have if it were asked for alone, and the state
//! of an Entity does not depend on the ones it was asked for beside.
//!
//! A target that gained a type is asked for beside others that are not, or by
//! another type. A block it was asked for by before is then narrowed to the
//! others, so that no source is asked for it again. The blocks whose requests a
//! source could not tell apart are narrowed alike, so they stay one request.

use crate::port::split_target::{AskingPhase, SplitTarget};
use andromeda_federation::outcome::ForwardedEntities;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    dereferenceable_uri::DereferenceableUri,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    tenant::TenantName,
};
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, info::RegistrationInfo},
    registration_matching::registered_entities::{named_types, narrowed_to_entities, registered_ids, registered_types},
};
use indexmap::IndexSet;
use std::{collections::HashSet, mem};

/// Targets asked for in one request to each source.
#[derive(Debug, Clone, Copy)]
pub struct SplitPage<'t>(&'t [SplitTarget]);

/// One round of requests: a request to the source of each registration asked.
#[derive(Debug)]
pub struct PartsRequest<'t> {
    /// The targets it names.
    targets: Vec<&'t SplitTarget>,
    /// The registrations, each with the blocks its source is asked by alone.
    registrations: Vec<ContextSourceRegistration>,
    /// Those blocks.
    asked: Vec<AskedBlock<'t>>,
}

/// One block a source is asked by.
#[derive(Debug)]
struct AskedBlock<'t> {
    /// The place of its registration among those asked.
    place: usize,
    /// The registration it is of.
    registration: Identifier,
    /// The block.
    block: RegistrationInfo,
    /// The block as the request is narrowed to it, `None` where it is so as it
    /// is.
    narrowed: Option<RegistrationInfo>,
    /// The targets asked for by it.
    due: Vec<&'t SplitTarget>,
}

/// One request of a page as its source sees it, and the blocks that lead to it.
#[derive(Debug)]
struct NamedTargets<'b> {
    /// Where the source is, and the tenant it is asked as.
    source: Option<(&'b DereferenceableUri, Option<&'b TenantName>)>,
    /// The targets it names.
    ids: Vec<&'b Identifier>,
    /// The types it names.
    types: IndexSet<&'b EntityTypeName>,
    /// The Attributes it names, none where it asks for every one.
    attributes: Vec<&'b AttributeName>,
    /// The places of the blocks among those asked by. A source that could not tell
    /// their requests apart is sent one, so they are narrowed alike.
    blocks: Vec<usize>,
}

impl<'t> SplitPage<'t> {
    /// The page of `targets`.
    #[must_use]
    pub const fn new(targets: &'t [SplitTarget]) -> SplitPage<'t> {
        SplitPage(targets)
    }

    /// The targets.
    #[must_use]
    pub const fn targets(&self) -> &'t [SplitTarget] {
        self.0
    }

    /// What is asked of the exclusive, redirect and inclusive ones among the
    /// `registrations` matching the page.
    #[must_use]
    pub fn asked_of_holders(&self, registrations: Vec<ContextSourceRegistration>) -> PartsRequest<'t> {
        PartsRequest::of(self.0.iter().collect(), registrations, AskingPhase::Holders)
    }

    /// What is asked of the auxiliary ones once the others gave the parts
    /// `answers` hold. They add to an Entity that exists and never supply a missing
    /// one (clause 4.3.6.2), so they are asked for the targets stored here and those
    /// a source holds.
    #[must_use]
    pub fn asked_of_supplements(&self, registrations: Vec<ContextSourceRegistration>, answers: &[ForwardedEntities]) -> PartsRequest<'t> {
        let answered: HashSet<&Identifier> = answers.iter().flat_map(|answer| &answer.entities).map(|received| received.state.id()).collect();
        let existing = self.0.iter().filter(|target| target.exists() || answered.contains(&target.id));
        PartsRequest::of(existing.collect(), registrations, AskingPhase::Supplements)
    }
}

impl<'t> PartsRequest<'t> {
    /// What is asked of `registrations` in `phase` for `targets`: the blocks no
    /// target is due at are left out, and the targets due at none.
    fn of(targets: Vec<&'t SplitTarget>, mut registrations: Vec<ContextSourceRegistration>, phase: AskingPhase) -> PartsRequest<'t> {
        let mut asked: Vec<AskedBlock<'t>> = Vec::new();
        for (place, registration) in registrations.iter_mut().enumerate() {
            for block in mem::take(&mut registration.coverage.information) {
                let due: Vec<&SplitTarget> = targets
                    .iter()
                    .copied()
                    .filter(|target| target.is_due_at(&registration.id, &block, phase))
                    .collect();
                if !due.is_empty() {
                    asked.push(AskedBlock {
                        place,
                        registration: registration.id.clone(), // clone: the registration is handed to the forwarding
                        block,
                        narrowed: None,
                        due,
                    });
                }
            }
        }
        let due: HashSet<&Identifier> = asked.iter().flat_map(|asked| &asked.due).map(|target| &target.id).collect();
        let targets: Vec<&SplitTarget> = targets.into_iter().filter(|target| due.contains(&target.id)).collect();
        narrow_where_asked_before(&mut asked, &targets, &registrations);
        for block in &asked {
            if let Some(registration) = registrations.get_mut(block.place) {
                registration.coverage.information.push(block.as_sent().clone()); // clone: the answers are read by the blocks the request takes
            }
        }
        registrations.retain(|registration| !registration.coverage.information.is_empty());
        PartsRequest { targets, registrations, asked }
    }

    /// The targets it names, none where nothing is asked.
    #[must_use]
    pub const fn targets(&self) -> &[&'t SplitTarget] {
        self.targets.as_slice()
    }

    /// The registrations whose sources are asked, each narrowed to the blocks its
    /// source is asked by. They are handed over once.
    #[must_use]
    pub fn take_registrations(&mut self) -> Vec<ContextSourceRegistration> {
        mem::take(&mut self.registrations)
    }

    /// `answers`, what the sources answered the request with, holding the parts of
    /// its targets alone, each answer beside the blocks its parts are registered
    /// by.
    #[must_use]
    pub fn parts_of(&self, mut answers: Vec<ForwardedEntities>) -> Vec<ForwardedEntities> {
        for answer in &mut answers {
            let blocks: Vec<&AskedBlock<'t>> = self.asked.iter().filter(|asked| asked.is_answered_by(answer)).collect();
            answer.entities.retain(|received| blocks.iter().any(|asked| asked.leads_to(received)));
            answer.information = blocks.into_iter().map(|asked| asked.block.clone()).collect(); // clone: the part of a target remembers who answered it
        }
        answers
    }
}

impl AskedBlock<'_> {
    /// The block as the request is narrowed to it.
    fn as_sent(&self) -> &RegistrationInfo {
        self.narrowed.as_ref().unwrap_or(&self.block)
    }

    /// Whether the block registers one of `targets` that is not asked for by it: its
    /// source was asked for that one before.
    fn was_asked_before(&self, targets: &[&SplitTarget]) -> bool {
        targets
            .iter()
            .any(|target| target.is_registered_by(&self.block) && !self.due.iter().any(|due| due.id == target.id))
    }

    /// Whether `answer` is one to a request narrowed to the block.
    fn is_answered_by(&self, answer: &ForwardedEntities) -> bool {
        answer.registration_id.as_ref() == Some(&self.registration) && answer.information.contains(self.as_sent())
    }

    /// Whether `received` is a part of a target asked for by the block: the block
    /// registers the target by a type the target is known by and the source holds
    /// it of.
    fn leads_to(&self, received: &ReceivedState) -> bool {
        let (id, held) = (received.state.id(), received.state.types().as_slice());
        let asked = self.due.iter().filter(|target| target.id == *id);
        asked
            .flat_map(|target| registered_types(&self.block, id, held).filter(|held| target.types.contains(held)))
            .next()
            .is_some()
    }
}

/// Narrow the blocks of `asked`, those `targets` are due at, whose request would
/// name a target its source was asked for by them before to the targets due at them.
/// `registrations` says whose blocks they are.
fn narrow_where_asked_before(asked: &mut [AskedBlock<'_>], targets: &[&SplitTarget], registrations: &[ContextSourceRegistration]) {
    if !asked.iter().any(|block| block.was_asked_before(targets)) {
        return;
    }
    let mut requests: Vec<NamedTargets<'_>> = Vec::new();
    for (place, block) in asked.iter().enumerate() {
        let named = NamedTargets::of(place, block, targets, registrations);
        match requests.iter_mut().find(|known| known.is_alike(&named)) {
            Some(known) => known.blocks.push(place),
            None => requests.push(named),
        }
    }
    let narrowed: Vec<(usize, RegistrationInfo)> = requests.iter().flat_map(|request| request.narrowed(asked, targets)).collect();
    for (place, block) in narrowed {
        if let Some(asked) = asked.get_mut(place) {
            asked.narrowed = Some(block);
        }
    }
}

impl<'b> NamedTargets<'b> {
    /// What a request for `targets` names, narrowed to `block`, the one at `place`.
    fn of(place: usize, block: &'b AskedBlock<'_>, targets: &[&'b SplitTarget], registrations: &'b [ContextSourceRegistration]) -> NamedTargets<'b> {
        let types: IndexSet<&EntityTypeName> = named_types(&block.block, targets.iter().flat_map(|target| &target.types)).collect();
        NamedTargets {
            source: registrations
                .get(block.place)
                .map(|registration| (&registration.access.endpoint, registration.tenant.as_ref())),
            ids: registered_ids(&block.block, targets.iter().map(|target| &target.id)).collect(),
            types,
            attributes: block.block.attribute_names().collect(),
            blocks: vec![place],
        }
    }

    /// Whether a source can't tell this request from `other`.
    fn is_alike(&self, other: &NamedTargets<'b>) -> bool {
        let addressed = |named: &NamedTargets<'b>| named.source.map(|(endpoint, tenant)| (endpoint.url(), tenant));
        addressed(self) == addressed(other) && self.ids == other.ids && self.types == other.types && self.attributes == other.attributes
    }

    /// Its blocks among `asked`, each by its place, narrowed to the ones of
    /// `targets` that are due at one of them. None where every other target it names
    /// is one no block of it registers.
    fn narrowed(&self, asked: &[AskedBlock<'_>], targets: &[&SplitTarget]) -> Vec<(usize, RegistrationInfo)> {
        let blocks = || self.blocks.iter().filter_map(|place| Some((*place, asked.get(*place)?)));
        let due: HashSet<&Identifier> = blocks().flat_map(|(_, block)| &block.due).map(|target| &target.id).collect();
        let was_asked_before = |target: &SplitTarget| !due.contains(&target.id) && blocks().any(|(_, block)| target.is_registered_by(&block.block));
        if !targets.iter().any(|target| was_asked_before(target)) {
            return Vec::new();
        }
        let ids: Vec<&Identifier> = self.ids.iter().copied().filter(|id| due.contains(id)).collect();
        let types: Vec<&EntityTypeName> = self.types.iter().copied().collect();
        blocks()
            .map(|(place, block)| (place, narrowed_to_entities(&block.block, &ids, &types)))
            .collect()
    }
}
