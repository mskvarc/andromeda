//! What a forwarded operation preselects its candidate registrations by
//! (clauses 4.3.6, 5.10.2.4 and 5.12).

use andromeda_ngsi_ld_query::{csr::expanded_entity_specification::ExpandedEntitySpecification, geo::compiled_geo_query::CompiledGeoQuery};

/// The members of a forwarded request a store narrows its candidate
/// registrations by, ahead of the typed judgement of each candidate.
///
/// The preselect keeps a superset of the registrations the typed judgement
/// keeps: a registration it leaves out is expired (clause 5.9.2.4), or covers
/// none of `entities`, or declares the geometry `geo` names and that
/// geometry's box misses every box a location matching `geo` can lie in.
#[derive(Debug, Clone, Copy, Default)]
pub struct RegistrationPreselect<'a> {
    /// The union of entity selectors the request asks for, each a clause 5.12
    /// specification; an empty slice places no constraint.
    pub entities: &'a [ExpandedEntitySpecification<'a>],
    /// The request's geoquery, matched against the geometry each registration
    /// declares (clause 5.10.2.4): a registration declaring no geometry of the
    /// kind it names is always kept. `None` places no constraint.
    pub geo: Option<&'a CompiledGeoQuery>,
}
