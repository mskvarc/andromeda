//! Listing the split Entities a hop of a stored query names (clauses 4.3.6.7,
//! 4.5.23.1 and 5.12).
//!
//! A Relationship may name an entity stored here that no source holds a part of.
//! What the registrations of the tenant do not match is asked of no source and
//! counts towards no limit, so a query is not refused for it (clause 4.12). It is
//! listed all the same, since another Relationship may declare it of a type a
//! source is registered for it by.
//!
//! An auxiliary source never supplies a missing entity (clause 4.3.6.2), so nobody is
//! asked either for one it alone is registered for and the store does not hold. The
//! pages after the first leave it out as they do one nobody is registered for. One
//! stored here is listed, since the source may add to it.

use crate::{
    error::EntityError,
    port::{
        linked_target::{LinkedTarget, TargetListing},
        target_coverage::{RegisteredTarget, TargetCoverage, TargetSupply},
    },
    query::{EntityQueryService, covered_targets::StoredQuery, target_limit::ListingPages},
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::filter::{
    listed_holders::{ListedHolders, RegisteredIdentifiers},
    reading::source_held_targets::SourceHeldTargets,
};

/// The hop whose targets are listed.
#[derive(Clone, Copy)]
pub(crate) struct ListedChain<'l> {
    /// The Relationships crossed to reach them, outermost first.
    pub(crate) chain: &'l [&'l AttributeIri],
    /// For each Relationship before the last, the entities it names that the
    /// next is not read on (see [`ListedHolders::EveryHolder`]).
    pub(crate) passed_over: &'l [Option<&'l SourceHeldTargets>],
}

/// The targets a listing leaves out.
#[derive(Debug, Default)]
pub(crate) struct LeftOut {
    /// The types no source that holds entities of its own is registered for, or for
    /// some alone: a target the store does not hold is left out when it has no other.
    pub(crate) uncovered: Vec<EntityTypeName>,
    /// Those of them no auxiliary source is registered for either, or for some alone:
    /// one the store holds a part of is left out when it has no other.
    pub(crate) unsupplemented: Vec<EntityTypeName>,
    /// The entities that are listed whatever their types.
    pub(crate) but_for: RegisteredIdentifiers,
    /// Those listed whatever their types where the store holds a part of them.
    pub(crate) but_for_stored: RegisteredIdentifiers,
    /// Whom the types lead to.
    pub(crate) leading_to: LeadingTo,
}

/// Whom the types a listing leaves out lead to. Relationships may name one entity by
/// several types, and it is listed by those of them that are not left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LeadingTo {
    /// To no source, so an entity listed by another type is asked for no less.
    #[default]
    Nobody,
    /// To auxiliary ones, which add to an entity once it exists (clause 4.3.6.2).
    AuxiliarySources,
}

/// What listing the targets of one hop came to.
#[derive(Default)]
pub(crate) struct ListedHop {
    /// The entities the hop names, but for those left out.
    pub(crate) named: Vec<Identifier>,
    /// Those a source is registered for.
    pub(crate) registered: Vec<RegisteredTarget>,
    /// The targets a page may have left out, `None` where none did.
    pub(crate) left_out: Option<LeftOut>,
}

impl LeftOut {
    /// Leave out the targets of `entity_type` that no source of `coverage` can be asked
    /// for: every one but those one is registered for by an identifier.
    fn leave_out(&mut self, entity_type: &EntityTypeName, coverage: &TargetCoverage) {
        if self.unsupplemented.contains(entity_type) {
            return;
        }
        let Some(held) = coverage.held_identifiers_of(entity_type) else {
            return;
        };
        if !self.uncovered.contains(entity_type) {
            self.uncovered.push(entity_type.clone()); // clone: the target is handed to the sources
            self.but_for.absorb(held);
        }
        let supplemented = coverage.supplemented_identifiers_of(entity_type);
        if supplemented.as_ref().is_none_or(|supplemented| !supplemented.is_empty()) {
            self.leading_to = LeadingTo::AuxiliarySources;
        }
        if let Some(supplemented) = supplemented {
            self.unsupplemented.push(entity_type.clone()); // clone: the target is handed to the sources
            self.but_for_stored.absorb(supplemented);
        }
    }
}

impl EntityQueryService {
    /// The targets the hop `listed` names, but for those of `left_out`, read from
    /// the entities `query` selects by what their own state decides.
    ///
    /// The targets are listed a page at a time. The types a page shows no source
    /// is registered for, or for some entities of alone, are left out of the pages
    /// after it, but for these entities: the store may name any number of the
    /// others.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when a source is registered for
    /// more than one request gathers, and the store's failure when a statement
    /// or the read of the registrations fails.
    pub(crate) async fn listed_split_targets(&self, query: StoredQuery<'_>, listed: ListedChain<'_>, mut left_out: LeftOut) -> Result<ListedHop, EntityError> {
        let mut listed_throughout: Option<LeftOut> = None;
        let mut hop = ListedHop::default();
        let mut pages = ListingPages::within(self.target_limit());
        loop {
            if !left_out.uncovered.is_empty() && listed_throughout.is_none() {
                // What a later page adds says nothing of the pages before it.
                listed_throughout = Some(LeftOut {
                    but_for: left_out.but_for.clone(), // clone: the pages after this one add to it
                    but_for_stored: left_out.but_for_stored.clone(),
                    ..LeftOut::default()
                });
            }
            let listing = TargetListing {
                chain: listed.chain,
                holders: ListedHolders::EveryHolder {
                    passed_over: listed.passed_over,
                    registered: &left_out.but_for,
                    supplemented: &left_out.but_for_stored,
                },
                uncovered: &left_out.uncovered,
                unsupplemented: &left_out.unsupplemented,
                from: pages.start(),
            };
            let page = self.query_store.linked_targets(query.target, query.compiled, &listing).await?;
            let coverage = self.coverage_of(&page.targets).await?;
            for entity_type in page.targets.iter().flat_map(|target| &target.types) {
                left_out.leave_out(entity_type, &coverage);
            }
            hop.named.extend(page.targets.iter().map(|target| target.id.clone())); // clone: the target is handed to the sources
            hop.registered
                .extend(page.targets.into_iter().filter_map(|target| coverage.registration_of(target)));
            let asked_for = hop.registered.iter().filter(|registered| registered.supply == TargetSupply::Held).count();
            if pages.turn(asked_for, page.continues_from)?.is_break() {
                break;
            }
        }
        hop.left_out = listed_throughout.map(|throughout| LeftOut {
            uncovered: left_out.uncovered,
            unsupplemented: left_out.unsupplemented,
            leading_to: left_out.leading_to,
            ..throughout
        });
        Ok(hop)
    }

    /// Those of `ids` the hop `listed` names, read from the entities `query` selects by
    /// what their own state decides, each by every type it is stored with or declared of.
    /// They are known already, so they count towards no limit.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when a statement fails, and
    /// [`EntityError::LinkedTargets`] when one entity is declared in more ways than a page
    /// reads.
    pub(crate) async fn identified_targets(
        &self,
        query: StoredQuery<'_>,
        listed: ListedChain<'_>,
        ids: &[Identifier],
    ) -> Result<Vec<LinkedTarget>, EntityError> {
        let mut pages = ListingPages::within(self.target_limit());
        let mut targets = Vec::with_capacity(ids.len());
        loop {
            let listing = TargetListing {
                chain: listed.chain,
                holders: ListedHolders::Identified {
                    passed_over: listed.passed_over,
                    ids,
                },
                uncovered: &[],
                unsupplemented: &[],
                from: pages.start(),
            };
            let page = self.query_store.linked_targets(query.target, query.compiled, &listing).await?;
            targets.extend(page.targets);
            if pages.turn(0, page.continues_from)?.is_break() {
                return Ok(targets);
            }
        }
    }

    /// Those of the split `targets` a context source is registered for, by the types one
    /// is registered for them by.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the registrations cannot be read.
    pub(crate) async fn registered_targets(&self, targets: Vec<LinkedTarget>) -> Result<Vec<RegisteredTarget>, EntityError> {
        let coverage = self.coverage_of(&targets).await?;
        Ok(targets.into_iter().filter_map(|target| coverage.registration_of(target)).collect())
    }
}
