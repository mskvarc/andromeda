//! What two purges at one source have in common, and what one leaves to the other (clause
//! 5.6.21.4).

use crate::forwarded_query::{
    client_purge::FilteredBy,
    purge_selection::PurgeSelection,
    purged_members::{PurgedMembers, includes},
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::identifier_axis::IdentifierAxis;
use std::collections::HashSet;

impl PurgeSelection {
    /// The same purge of every entity but those of `named`.
    pub(crate) fn but(&self, named: &[Identifier]) -> PurgeSelection {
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
            (IdentifierAxis::Ids(ids), IdentifierAxis::Ids(others)) => {
                let others: HashSet<&Identifier> = others.iter().collect();
                ids.iter()
                    .any(|id| others.contains(id) && !self.except.contains(id) && !other.except.contains(id))
            }
            (IdentifierAxis::Ids(ids), IdentifierAxis::Any | IdentifierAxis::Pattern(_)) => ids.iter().any(|id| other.may_name(id)),
            (IdentifierAxis::Any | IdentifierAxis::Pattern(_), IdentifierAxis::Ids(ids)) => ids.iter().any(|id| self.may_name(id)),
            (IdentifierAxis::Any | IdentifierAxis::Pattern(_), IdentifierAxis::Any | IdentifierAxis::Pattern(_)) => true,
        }
    }

    /// Whether an entity that carries `types` is of the ones it names, as far as its types
    /// tell.
    pub(crate) fn is_of_types(&self, types: &[EntityTypeName]) -> bool {
        self.types.are_carried_by(types)
    }

    /// The entities, where the purge names each by its identifier.
    pub(crate) fn identifiers(&self) -> Option<&[Identifier]> {
        self.entities.named_ids().filter(|ids| !ids.is_empty())
    }

    /// Whether the entities have to be of a type.
    pub(crate) const fn names_types(&self) -> bool {
        self.entities.type_selection.is_some()
    }

    /// Whether the entities of both have to be of the same types, however each spells them.
    pub(crate) fn names_the_types_of(&self, other: &PurgeSelection) -> bool {
        self.types == other.types
    }

    /// Whether both name the same entities.
    pub(crate) fn names_the_same_as(&self, other: &PurgeSelection) -> bool {
        let (own, others) = (&self.entities, &other.entities);
        own.ids == others.ids && own.id_pattern == others.id_pattern && self.within == other.within && self.names_the_types_of(other)
    }

    /// Whether the filters ask no more of what goes than to be there.
    pub(crate) fn is_filtered_by_presence(&self) -> bool {
        self.filtered_by == FilteredBy::Presence
    }

    /// The entities it names, to tell many identifiers by.
    pub(crate) fn named(&self) -> NamedEntities<'_> {
        NamedEntities {
            listed: self.identifiers().map(|ids| ids.iter().collect()),
            selection: self,
        }
    }

    /// Whether each deletes of an entity what the other does.
    pub(crate) fn deletes_the_same_as(&self, other: &PurgeSelection) -> bool {
        self.members.include(&other.members) && other.members.include(&self.members)
    }

    /// Whether what a filter reads of an entity goes with both alike, so that neither hides
    /// from the other one it hasn't purged of that already.
    pub(crate) fn hides_the_same_as(&self, other: &PurgeSelection) -> bool {
        includes(&self.filtered, &other.filtered) && includes(&other.filtered, &self.filtered)
    }

    /// Whether `other` deletes the same of entities of the same types.
    pub(crate) fn differs_by_identifiers_from(&self, other: &PurgeSelection) -> bool {
        self.names_the_types_of(other) && self.deletes_the_same_as(other)
    }

    /// Name the entities `other` names by their identifiers as well.
    pub(crate) fn add_entities_of(&mut self, other: PurgeSelection) {
        self.entities.ids.extend(other.entities.ids);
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
}

/// The entities a purge names, its list of identifiers read once.
pub(crate) struct NamedEntities<'s> {
    /// The identifiers it lists, `None` where it names its entities otherwise.
    listed: Option<HashSet<&'s Identifier>>,
    /// The purge.
    selection: &'s PurgeSelection,
}

impl NamedEntities<'_> {
    /// Whether `id` may be one of them, as [`PurgeSelection::may_name`] tells.
    pub(crate) fn may_hold(&self, id: &Identifier) -> bool {
        match &self.listed {
            Some(listed) => listed.contains(id) && !self.selection.except.contains(id),
            None => self.selection.may_name(id),
        }
    }
}
