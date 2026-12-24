//! An entity a Relationship declares to be held somewhere in the distributed
//! system (clause 4.5.23.1), and the listing of those a query's hops name.

use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier, uri::Uri};

/// The target of a Relationship annotated with an `objectType`, which the
/// store does not hold and a context source may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedTarget {
    /// The entity the Relationship names.
    pub id: Identifier,
    /// The types the `objectType` declares it of, at least one.
    pub object_types: Vec<EntityTypeName>,
}

/// Which targets a page of a listing holds.
#[derive(Debug, Clone, Copy)]
pub struct TargetListing<'l> {
    /// The Relationships crossed to reach the targets, outermost first.
    pub chain: &'l [&'l AttributeIri],
    /// The types no context source is registered for: a target declared of
    /// these alone is left out.
    pub uncovered: &'l [EntityTypeName],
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
