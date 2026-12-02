//! What the walk asks term selection about: the property a key is selected
//! for, and the type an `@type` value is compacted for.

use crate::reserved_terms::ReservedMember;
use andromeda_ngsi_ld_geometry::geometry_type::GeometryType;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use jsonld::syntax::Keyword;

/// The property a key is selected for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Property<'p> {
    /// A member NGSI-LD reserves.
    Reserved(ReservedMember),
    /// An attribute, by its expanded name. A name that is neither an IRI nor
    /// a blank node identifier names no property, so it has no key.
    Attribute(&'p str),
    /// A member of a structured value or a foreign member of a geometry, by
    /// its expanded name, which expansion keeps whatever it is (JSON-LD 1.1
    /// expansion algorithm step 13.3).
    Member(&'p str),
    /// A keyword written as a property: the `@list` of a list held in another
    /// list.
    Keyword(Keyword),
}

/// The type an `@type` value is compacted for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TypeName<'n> {
    /// The family of an attribute instance.
    Family(AttributeType),
    /// The `GeoJSON` type of a geometry node.
    Geometry(GeometryType),
    /// An entity or node type, by its expanded name.
    Named(&'n str),
}
