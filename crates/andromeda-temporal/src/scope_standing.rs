//! Whether the lists of a temporal read keep the reified Scope (clauses 4.18 and
//! 4.21).

use andromeda_linked_retrieval::{keyword::Keyword, narrowing::list::ListInForce};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use iri_rs::IriBuf;

/// Whether the lists of a read keep the reified Scope of a Temporal Evolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeStanding {
    /// The Scope stays.
    Kept,
    /// The Scope goes.
    LeftOut,
}

impl ScopeStanding {
    /// The standing of the Scope under `list`, which names it by its keyword.
    pub(crate) fn under(list: &ListInForce<'_>) -> ScopeStanding {
        if list.keeps_keyword(Keyword::Scope) {
            ScopeStanding::Kept
        } else {
            ScopeStanding::LeftOut
        }
    }

    /// The standing of the Scope under an `attrs` list of the expanded names
    /// `attrs`, which names it as the Property it is in the temporal
    /// representation (clause 4.18); an empty list leaves nothing out.
    pub(crate) fn named_by(attrs: &[IriBuf]) -> ScopeStanding {
        if attrs.is_empty() || attrs.iter().any(|iri| iri.as_str() == expanded_properties::SCOPE.as_str()) {
            ScopeStanding::Kept
        } else {
            ScopeStanding::LeftOut
        }
    }
}
