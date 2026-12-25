//! An entity a Relationship names that a context source may hold, whole or a part
//! of it (clauses 4.3.6.7 and 4.5.23.1), and the listing of those a query's hops
//! name.

use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier, uri::Uri};
use andromeda_ngsi_ld_query::filter::{listed_holders::ListedHolders, reading::source_held_targets::TargetHolders};

/// The target of a Relationship a context source may be asked for: one the
/// store does not hold, named by a Relationship annotated with an `objectType`,
/// or, with split Entities, one it holds a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedTarget {
    /// The entity the Relationship names.
    pub id: Identifier,
    /// The types it is asked for by, at least one: those the store holds of it
    /// and those the `objectType` declares it of.
    pub types: Vec<EntityTypeName>,
    /// Who may hold it.
    pub holders: TargetHolders,
}

/// Which targets a page of a listing holds.
#[derive(Debug, Clone, Copy)]
pub struct TargetListing<'l> {
    /// The Relationships crossed to reach the targets, outermost first.
    pub chain: &'l [&'l AttributeIri],
    /// Which of the entities named are listed, by who holds them.
    pub holders: ListedHolders<'l>,
    /// The types no context source that holds entities of its own is registered for,
    /// or for some entities alone: a target of these alone that the store does not hold
    /// is left out unless `holders` lists it.
    pub uncovered: &'l [EntityTypeName],
    /// Those of them no auxiliary source is registered for either, or for some
    /// entities alone: one of these alone that the store holds a part of is left out
    /// unless `holders` lists it.
    pub unsupplemented: &'l [EntityTypeName],
    /// The object the page starts at, `None` for the first page.
    pub from: Option<&'l Uri>,
}

/// One page of a listing, its targets in the order of their identifiers.
#[derive(Debug, Clone, Default)]
pub struct ListedTargets {
    /// The targets, each once.
    pub targets: Vec<LinkedTarget>,
    /// The object the next page starts at, `None` after the last page.
    pub continues_from: Option<Uri>,
}
