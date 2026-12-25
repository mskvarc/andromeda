//! What a purge forwarded to one registration deletes of an entity (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::client_purge::{ClientPurge, named_by},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;
use andromeda_ngsi_ld_query::projection::purge::PurgeMode;

/// What goes of each entity a purge selects at a source, the names spelled in the
/// forwarding context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PurgedMembers {
    /// The entity itself.
    Entity,
    /// These attributes, written as `drop`.
    Listed(Vec<AttributeName>),
    /// Every attribute but these, written as `keep`.
    AllBut(Vec<AttributeName>),
}

/// Add to `names` those of `others` it doesn't hold.
pub(super) fn add_missing(names: &mut Vec<AttributeName>, others: Vec<AttributeName>) {
    for name in others {
        if !names.contains(&name) {
            names.push(name);
        }
    }
}

/// What a purge deletes of an entity one information block covers.
pub(super) struct BlockPurge {
    /// What goes.
    pub(super) members: PurgedMembers,
    /// The attributes among them the client's filters read.
    pub(super) filtered: Vec<AttributeName>,
}

impl BlockPurge {
    /// What `purge` deletes of an entity `block` covers, `None` when that is nothing.
    ///
    /// A source reads a `keep` as every attribute but the ones listed, so where the block
    /// declares attributes, the `keep` becomes the `drop` of those it leaves out.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a name of the client cannot be expanded
    /// against the request context, and [`FederationError::Internal`] when an attribute
    /// does not spell as a name in the forwarding context.
    pub(super) async fn of(purge: &ClientPurge<'_>, block: &RegistrationInfo, names: &ForwardedNames<'_>) -> Result<Option<BlockPurge>, FederationError> {
        if !purge.takes_from(block) {
            return Ok(None);
        }
        let declared: Vec<&AttributeName> = block.attribute_names().collect();
        let filtered = purge.filtered().filter(|name| declared.is_empty() || declared.contains(name));
        let filtered = filtered.map(|name| names.compact_attr(name)).collect::<Result<_, _>>()?;
        let members = if declared.is_empty() {
            let mut listed = Vec::new();
            for name in named_by(purge.mode()) {
                listed.push(names.attr(name).await?);
            }
            match purge.mode() {
                PurgeMode::DeleteEntities => PurgedMembers::Entity,
                PurgeMode::Drop { .. } => PurgedMembers::Listed(listed),
                PurgeMode::Keep { .. } => PurgedMembers::AllBut(listed),
            }
        } else {
            match purge.mode() {
                PurgeMode::DeleteEntities => PurgedMembers::Entity,
                PurgeMode::Drop { .. } | PurgeMode::Keep { .. } => {
                    let going = declared.into_iter().filter(|name| purge.deletes(name.as_str()));
                    PurgedMembers::Listed(going.map(|name| names.compact_attr(name)).collect::<Result<_, _>>()?)
                }
            }
        };
        Ok(Some(BlockPurge { members, filtered }))
    }
}

impl PurgedMembers {
    /// These and `others`, both of one client's purge, in one purge of the entities each
    /// is deleted of. A `keep` deletes whatever another block lists beside it.
    pub(super) fn joined(self, others: PurgedMembers) -> PurgedMembers {
        match (self, others) {
            (PurgedMembers::Entity, _) | (PurgedMembers::Listed(_) | PurgedMembers::AllBut(_), PurgedMembers::Entity) => PurgedMembers::Entity,
            (PurgedMembers::AllBut(kept), PurgedMembers::Listed(_) | PurgedMembers::AllBut(_)) | (PurgedMembers::Listed(_), PurgedMembers::AllBut(kept)) => {
                PurgedMembers::AllBut(kept)
            }
            (PurgedMembers::Listed(mut names), PurgedMembers::Listed(others)) => {
                add_missing(&mut names, others);
                PurgedMembers::Listed(names)
            }
        }
    }

    /// These without the attributes `filtered`, `None` where nothing else is listed and
    /// for the entity itself, which goes whole.
    pub(super) fn but(&self, filtered: &[AttributeName]) -> Option<PurgedMembers> {
        match self {
            PurgedMembers::Entity => None,
            PurgedMembers::Listed(names) => {
                let others: Vec<AttributeName> = names.iter().filter(|name| !filtered.contains(name)).cloned().collect(); // clone: the purge of `filtered` keeps the list it is taken from
                (!others.is_empty()).then_some(PurgedMembers::Listed(others))
            }
            PurgedMembers::AllBut(kept) => Some(PurgedMembers::AllBut(kept.iter().chain(filtered).cloned().collect())), // clone: the purge owns the names it writes
        }
    }

    /// The parameter these are written as, `None` for the entity itself.
    pub(super) fn parameter(&self) -> Option<(ForwardedParameter, String)> {
        let list = |names: &[AttributeName]| names.iter().map(AttributeName::as_str).collect::<Vec<_>>().join(",");
        match self {
            PurgedMembers::Entity => None,
            PurgedMembers::Listed(names) => Some((ForwardedParameter::Drop, list(names))),
            PurgedMembers::AllBut(names) => Some((ForwardedParameter::Keep, list(names))),
        }
    }
}
