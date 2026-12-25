//! What the context sources are asked of a page of split Entities, and what each
//! answer says of whom (clauses 4.3.6.2, 4.3.6.3 and 5.12).
//!
//! One query to a source names every target of the page a block of its registration
//! covers, and the types of them all, so the source answers each of them by the types of
//! the others too. All of it is an answer: the target is not asked for again by that block
//! and any of these types, and it is the target that says which part is its own
//! ([`SplitTarget`]). Another block that comes to lead to it has it asked for all the same,
//! even by a query its source can't tell from the first.
//!
//! A target that gained a type is asked for beside others that did not, or by another
//! type. A block it was asked for by before is then narrowed to the others, so that no
//! source is asked for it by the block again. The blocks whose queries a source could not
//! tell apart are narrowed alike, so they stay one query.
//!
//! A source that takes no query is asked for one target at a time, by the blocks that
//! target is due at and no other.

use crate::port::{asked_block::AskedBlock, asked_part::AskedPart, settled_request::settled, split_target::SplitTarget};
use andromeda_federation::{linked_entity_read::LinkedEntityBinding, outcome::ForwardedEntities};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    dereferenceable_uri::DereferenceableUri,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    tenant::TenantName,
};
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, info::RegistrationInfo},
    registration_matching::registered_entities::{named_types, narrowed_to_entities, registered_ids},
};
use indexmap::IndexSet;
use std::{collections::HashSet, mem};

/// Targets asked for in one request to each source.
#[derive(Debug, Clone, Copy)]
pub struct SplitPage<'t>(&'t [&'t SplitTarget]);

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

/// The retrieval of one target from the sources that offer no query.
#[derive(Debug)]
pub struct PartRetrieval<'t> {
    /// The target.
    pub target: &'t SplitTarget,
    /// The registrations that lead to the sources, each narrowed to the blocks the target
    /// is due at.
    pub registrations: Vec<ContextSourceRegistration>,
}

/// One query of a page as its source sees it, and the blocks that lead to it.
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
    /// their queries apart is sent one, so they are narrowed alike.
    blocks: Vec<usize>,
}

impl<'t> SplitPage<'t> {
    /// The page of `targets`.
    #[must_use]
    pub const fn new(targets: &'t [&'t SplitTarget]) -> SplitPage<'t> {
        SplitPage(targets)
    }

    /// The targets.
    #[must_use]
    pub const fn targets(&self) -> &'t [&'t SplitTarget] {
        self.0
    }

    /// What is asked of the exclusive, redirect and inclusive ones among the
    /// `registrations` matching the page.
    #[must_use]
    pub fn asked_of_holders(&self, registrations: Vec<ContextSourceRegistration>) -> PartsRequest<'t> {
        PartsRequest::of(self.0.to_vec(), registrations)
    }

    /// What is asked of the auxiliary ones once the others answered `held`. They add to
    /// an Entity that exists and never supply a missing one (clause 4.3.6.2), so they are
    /// asked for the targets stored here and those a source holds.
    #[must_use]
    pub fn asked_of_supplements(&self, registrations: Vec<ContextSourceRegistration>, held: &[AskedPart]) -> PartsRequest<'t> {
        let is_held = |target: &SplitTarget| held.iter().any(|asked| asked.id == target.id && target.owns(asked));
        let existing = self.0.iter().copied().filter(|target| target.exists() || is_held(target));
        PartsRequest::of(existing.collect(), registrations)
    }
}

impl<'t> PartsRequest<'t> {
    /// What is asked of `registrations` for `targets`: the blocks no target is due at
    /// are left out, and the targets due at none.
    fn of(targets: Vec<&'t SplitTarget>, mut registrations: Vec<ContextSourceRegistration>) -> PartsRequest<'t> {
        let mut asked: Vec<AskedBlock<'t>> = Vec::new();
        for (place, registration) in registrations.iter_mut().enumerate() {
            // One that advertises neither operation is asked for nothing.
            let Some(binding) = LinkedEntityBinding::of(registration) else {
                registration.coverage.information.clear();
                continue;
            };
            for block in mem::take(&mut registration.coverage.information) {
                let due: Vec<&SplitTarget> = targets.iter().copied().filter(|target| target.is_due_at(&registration.id, &block)).collect();
                if !due.is_empty() {
                    asked.push(AskedBlock {
                        place,
                        registration: registration.id.clone(), // clone: the registration is handed to the forwarding
                        mode: registration.access.mode.unwrap_or_default(),
                        binding,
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

    /// The registrations whose sources are sent a query naming the targets, each
    /// narrowed to the blocks its source is asked by. They are handed over once.
    #[must_use]
    pub fn take_queried(&mut self) -> Vec<ContextSourceRegistration> {
        self.taken(LinkedEntityBinding::Query)
    }

    /// The targets to retrieve from the sources that offer no query. Their registrations
    /// are handed over once.
    #[must_use]
    pub fn take_retrieved(&mut self) -> Vec<PartRetrieval<'t>> {
        let mut registrations = self.taken(LinkedEntityBinding::Retrieval);
        for registration in &mut registrations {
            registration.coverage.information.clear();
        }
        let of_target = |target: &'t SplitTarget| PartRetrieval {
            target,
            registrations: registrations.iter().filter_map(|registration| self.narrowed_to(target, registration)).collect(),
        };
        let retrievals = self.targets.iter().map(|target| of_target(target));
        retrievals.filter(|retrieval| !retrieval.registrations.is_empty()).collect()
    }

    /// `registration` with those of its blocks alone `target` is asked for by, `None`
    /// where it is asked for by none.
    fn narrowed_to(&self, target: &SplitTarget, registration: &ContextSourceRegistration) -> Option<ContextSourceRegistration> {
        let blocks = self.asked.iter().filter(|asked| asked.registration == registration.id && asked.is_for(target));
        let information: Vec<RegistrationInfo> = blocks.map(|asked| asked.as_sent().clone()).collect(); // clone: the answers are read by the blocks the request takes
        (!information.is_empty()).then(|| {
            let mut narrowed = registration.clone(); // clone: one retrieval for each target of the registration
            narrowed.coverage.information = information;
            narrowed
        })
    }

    /// The registrations whose sources are asked as `binding` says.
    fn taken(&mut self, binding: LinkedEntityBinding) -> Vec<ContextSourceRegistration> {
        let asked_so = |registration: &mut ContextSourceRegistration| LinkedEntityBinding::of(registration) == Some(binding);
        self.registrations.extract_if(.., asked_so).collect()
    }

    /// What the sources sent a query answered of each target, their parts taken out of
    /// `answers`, `None` where the query failed as a whole.
    #[must_use]
    pub fn queried(&self, answers: Option<&mut [ForwardedEntities]>) -> Vec<AskedPart> {
        let blocks = self.asked.iter().filter(|asked| asked.binding == LinkedEntityBinding::Query);
        settled(blocks.collect(), &self.targets, answers)
    }

    /// The first target the source of `answer` was asked for by the request `answer` is
    /// one to, the first of them all where no source was asked.
    #[must_use]
    pub fn first_asked_of(&self, answer: &ForwardedEntities) -> Option<&'t Identifier> {
        let is_asked_for = |target: &SplitTarget| self.asked.iter().any(|asked| asked.is_answered_by(answer) && asked.is_for(target));
        let first = self.targets.iter().find(|target| is_asked_for(target)).or_else(|| self.targets.first());
        first.map(|target| &target.id)
    }

    /// What the sources of `registrations` answered the retrieval of `target`, their parts
    /// taken out of `answers`, `None` where nobody answered it.
    #[must_use]
    pub fn retrieved(&self, target: &'t SplitTarget, registrations: &[Identifier], answers: Option<&mut [ForwardedEntities]>) -> Vec<AskedPart> {
        let blocks = self
            .asked
            .iter()
            .filter(|asked| registrations.contains(&asked.registration) && asked.is_for(target));
        settled(blocks.collect(), &[target], answers)
    }
}

/// Narrow the blocks of `asked`, those `targets` are due at, whose query would name a
/// target its source was asked for by them before to the targets due at them. A
/// retrieval names a target that is due alone. `registrations` says whose blocks they are.
fn narrow_where_asked_before(asked: &mut [AskedBlock<'_>], targets: &[&SplitTarget], registrations: &[ContextSourceRegistration]) {
    let is_queried = |block: &AskedBlock<'_>| block.binding == LinkedEntityBinding::Query;
    if !asked.iter().any(|block| is_queried(block) && block.was_asked_before(targets)) {
        return;
    }
    let mut requests: Vec<NamedTargets<'_>> = Vec::new();
    for (place, block) in asked.iter().enumerate().filter(|(_, block)| is_queried(block)) {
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
    /// What a query for `targets` names, narrowed to `block`, the one at `place`.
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
    /// `targets` that are due at one of them. None where its source was asked for none
    /// of the others by one of them.
    fn narrowed(&self, asked: &[AskedBlock<'_>], targets: &[&SplitTarget]) -> Vec<(usize, RegistrationInfo)> {
        let blocks = || self.blocks.iter().filter_map(|place| Some((*place, asked.get(*place)?)));
        let due: HashSet<&Identifier> = blocks().flat_map(|(_, block)| &block.due).map(|target| &target.id).collect();
        let was_asked_before =
            |target: &SplitTarget| !due.contains(&target.id) && blocks().any(|(_, block)| target.was_asked_at(&block.registration, &block.block));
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
