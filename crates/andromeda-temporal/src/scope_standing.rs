//! Whether the lists of a temporal read keep the reified Scope (clauses 4.18 and
//! 4.21).

use andromeda_linked_retrieval::{keyword::Keyword, narrowing::list::ListInForce};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use iri_rs::IriBuf;

/// The standing of the Scope under `list`, which names it by its keyword.
pub(crate) fn standing_under(list: &ListInForce<'_>) -> ScopeStanding {
    if list.keeps_keyword(Keyword::Scope) {
        ScopeStanding::Kept
    } else {
        ScopeStanding::LeftOut
    }
}

/// The standing of the Scope under an `attrs` list of the expanded names
/// `attrs`, which names it as the Property it is in the temporal
/// representation (clause 4.18); an empty list leaves nothing out.
pub(crate) fn standing_named_by(attrs: &[IriBuf]) -> ScopeStanding {
    if attrs.is_empty() || attrs.iter().any(|iri| iri.as_str() == expanded_properties::SCOPE.as_str()) {
        ScopeStanding::Kept
    } else {
        ScopeStanding::LeftOut
    }
}
