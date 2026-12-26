//! What two purges at one source have in common, and what one leaves to the other (clause
//! 5.6.21.4).

use crate::forwarded_query::{purge_selection::PurgeSelection, purged_members::PurgedMembers};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::identifier_axis::IdentifierAxis;

impl PurgeSelection {
    /// The same purge of every entity but those of `named`.
    pub(in crate::forwarded_query) fn but(&self, named: &[Identifier]) -> PurgeSelection {
        // clone: what is left to purge outlives the purge of what was named
        PurgeSelection {
            except: named.iter().cloned().collect(),
            ..self.clone()
        }
    }

    /// Whether the purge may name the entity `id`, as far as its identifier tells.
    pub(crate) fn may_name(&self, id: &Identifier) -> bool {
        let registered = self.within.as_ref().map_or(IdentifierAxis::Any, IdentifierAxis::Pattern);
        self.entities.identifier_axis().admits(id) && registered.admits(id) && !self.except.contains(id)
    }

    /// Whether an entity can be named by this purge and by `other`, as far as their
    /// identifiers tell.
    pub(crate) fn may_share_an_entity_with(&self, other: &PurgeSelection) -> bool {
        match (self.entities.identifier_axis(), other.entities.identifier_axis()) {
            (IdentifierAxis::Ids(ids), _) => ids.iter().any(|id| other.may_name(id)),
            (IdentifierAxis::Any | IdentifierAxis::Pattern(_), IdentifierAxis::Ids(ids)) => ids.iter().any(|id| self.may_name(id)),
            (IdentifierAxis::Any | IdentifierAxis::Pattern(_), IdentifierAxis::Any | IdentifierAxis::Pattern(_)) => true,
        }
    }

    /// Whether the entities it names go whole, so that nothing is left of them.
    pub(crate) fn takes_entities(&self) -> bool {
        self.members == PurgedMembers::Entity
    }

    /// Whether whatever `other`, a purge under the same registration, deletes of an entity
    /// goes with this one as well.
    pub(crate) fn deletes_all_of(&self, other: &PurgeSelection) -> bool {
        self.members.include(&other.members)
    }

    /// Whether whatever `left_out`, what the source of the same registration may hold beside
    /// the entities it named, is to lose goes with this purge and the one it was taken apart
    /// from.
    pub(crate) fn makes_up_for(&self, left_out: &PurgeSelection) -> bool {
        self.altogether.include(&left_out.members)
    }
}
