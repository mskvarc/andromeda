//! Listing the split Entities a hop of a stored query names (clauses 4.3.6.7,
//! 4.5.23.1 and 5.12).
//!
//! A Relationship may name an entity stored here that no source holds a part of.
//! What the registrations of the tenant do not match is asked of no source and
//! counts towards no limit, so a query is not refused for it (clause 4.12). It is
//! listed all the same, since another Relationship may declare it of a type a
//! source is registered for it by.

use crate::{
    error::EntityError,
    port::{
        linked_target::{LinkedTarget, TargetListing},
        target_coverage::{RegisteredTarget, TargetSupply},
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
#[derive(Default)]
pub(crate) struct LeftOut {
    /// The types left out: a target is left out when it has no other.
    pub(crate) types: Vec<EntityTypeName>,
    /// The entities that are listed whatever their types.
    pub(crate) but_for: RegisteredIdentifiers,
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

impl EntityQueryService {
    /// The targets the hop `listed` names, but for those of `left_out`, read from
    /// the entities `query` selects by what their own state decides.
    ///
    /// The targets are listed a page at a time. The types a page shows no source
    /// is registered for, or for some entities of alone, are left out of the pages
    /// after it, but for these entities: the store may hold any number of the
    /// others.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when a source is registered for
    /// more than one request gathers, and the store's failure when a statement
    /// or the read of the registrations fails.
    pub(crate) async fn listed_split_targets(&self, query: StoredQuery<'_>, listed: ListedChain<'_>, mut left_out: LeftOut) -> Result<ListedHop, EntityError> {
        let mut listed_throughout: Option<RegisteredIdentifiers> = None;
        let mut hop = ListedHop::default();
        let mut pages = ListingPages::within(self.target_limit());
        loop {
            if !left_out.types.is_empty() && listed_throughout.is_none() {
                // What a later page adds says nothing of the pages before it.
                listed_throughout = Some(left_out.but_for.clone()); // clone: the pages after this one add to it
            }
            let listing = TargetListing {
                chain: listed.chain,
                holders: ListedHolders::EveryHolder {
                    passed_over: listed.passed_over,
                    registered: &left_out.but_for,
                },
                uncovered: &left_out.types,
                from: pages.start(),
            };
            let page = self.query_store.linked_targets(query.target, query.compiled, &listing).await?;
            let coverage = self.coverage_of(&page.targets).await?;
            for entity_type in page.targets.iter().flat_map(|target| &target.types) {
                if !left_out.types.contains(entity_type)
                    && let Some(identified) = coverage.identifiers_of(entity_type)
                {
                    left_out.types.push(entity_type.clone()); // clone: the target is handed to the sources
                    left_out.but_for.absorb(identified);
                }
            }
            hop.named.extend(page.targets.iter().map(|target| target.id.clone())); // clone: the target is handed to the sources
            hop.registered
                .extend(page.targets.into_iter().filter_map(|target| coverage.registration_of(target)));
            let asked_for = hop.registered.iter().filter(|registered| registered.supply == TargetSupply::Held).count();
            if pages.turn(asked_for, page.continues_from)?.is_break() {
                break;
            }
        }
        hop.left_out = listed_throughout.map(|but_for| LeftOut {
            types: left_out.types,
            but_for,
        });
        Ok(hop)
    }

    /// Those of the split `targets` a context source is registered for, by the
    /// types one is registered for them by.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the registrations cannot be read.
    pub(crate) async fn registered_targets(&self, targets: Vec<LinkedTarget>) -> Result<Vec<RegisteredTarget>, EntityError> {
        let coverage = self.coverage_of(&targets).await?;
        Ok(targets.into_iter().filter_map(|target| coverage.registration_of(target)).collect())
    }
}
