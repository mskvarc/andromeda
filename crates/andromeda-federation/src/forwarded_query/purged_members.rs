//! What a purge forwarded to one registration deletes of an entity (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_names::{ForwardedNames, forwarded_name},
    forwarded_parameter::ForwardedParameter,
    forwarded_query::client_purge::{ClientPurge, FilteredBy},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;
use andromeda_ngsi_ld_query::projection::purge::PurgeMode;

/// An attribute a purge names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PurgedName {
    /// Its IRI, by which two purges are compared: the forwarding contexts of two
    /// registrations can spell one attribute differently, and two attributes alike.
    iri: AttributeName,
    /// What the forwarding context calls it.
    spelled: AttributeName,
}

impl PurgedName {
    /// The registered attribute `iri`, spelled as `names` has it.
    fn registered(iri: &AttributeName, names: &ForwardedNames<'_>) -> Result<PurgedName, FederationError> {
        Ok(PurgedName {
            iri: iri.clone(), // clone: the purge outlives the registration
            spelled: names.compact_attr(iri)?,
        })
    }
}

#[cfg(test)]
impl PurgedName {
    /// An attribute whose IRI and spelling are both `name`.
    pub(super) fn of(name: &str) -> PurgedName {
        let name: AttributeName = name.parse().expect("a valid name");
        PurgedName {
            iri: name.clone(),
            spelled: name,
        }
    }
}

/// Whether `name` is one of `names`.
fn holds(names: &[PurgedName], name: &PurgedName) -> bool {
    names.iter().any(|known| known.iri == name.iri)
}

/// Whether every one of `others` is one of `names`.
pub(super) fn includes(names: &[PurgedName], others: &[PurgedName]) -> bool {
    others.iter().all(|name| holds(names, name))
}

/// `names`, each spelled as its IRI, which a source reads under any context (clause 4.5.1).
pub(super) fn in_full(names: Vec<PurgedName>) -> Vec<PurgedName> {
    let full = names.into_iter().map(|PurgedName { iri, spelled: _ }| PurgedName { spelled: iri.clone(), iri }); // clone: the name is its own spelling
    full.collect()
}

/// What goes of each entity a purge selects at a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PurgedMembers {
    /// The entity itself.
    Entity,
    /// These attributes, written as `drop`.
    Listed(Vec<PurgedName>),
    /// Every attribute but these, written as `keep`.
    AllBut(Vec<PurgedName>),
}

/// Add to `names` those of `others` it doesn't hold.
pub(super) fn add_missing(names: &mut Vec<PurgedName>, others: Vec<PurgedName>) {
    for name in others {
        if !holds(names, &name) {
            names.push(name);
        }
    }
}

/// What a purge deletes of an entity one information block covers.
pub(super) struct BlockPurge {
    /// What goes.
    pub(super) members: PurgedMembers,
    /// The attributes among them the client's filters read.
    pub(super) filtered: Vec<PurgedName>,
    /// What the filters ask of these.
    pub(super) filtered_by: FilteredBy,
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
        let filtered: Vec<&AttributeName> = purge.filtered().filter(|name| declared.is_empty() || declared.contains(name)).collect();
        let filtered_by = filtered.iter().map(|name| purge.filters_by(name)).max().unwrap_or(FilteredBy::Presence);
        let filtered = filtered.into_iter().map(|name| PurgedName::registered(name, names)).collect::<Result<_, _>>()?;
        let members = if declared.is_empty() {
            let mut listed = Vec::new();
            for (name, iri) in purge.listed() {
                listed.push(PurgedName {
                    iri: forwarded_name(iri.as_str())?,
                    spelled: names.attr(name).await?,
                });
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
                    PurgedMembers::Listed(going.map(|name| PurgedName::registered(name, names)).collect::<Result<_, _>>()?)
                }
            }
        };
        Ok(Some(BlockPurge {
            members,
            filtered,
            filtered_by,
        }))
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

    /// Whether all of `others` goes with these.
    pub(super) fn include(&self, others: &PurgedMembers) -> bool {
        match (self, others) {
            (PurgedMembers::Entity, _) => true,
            (PurgedMembers::Listed(_) | PurgedMembers::AllBut(_), PurgedMembers::Entity) | (PurgedMembers::Listed(_), PurgedMembers::AllBut(_)) => false,
            (PurgedMembers::Listed(names), PurgedMembers::Listed(others)) => includes(names, others),
            (PurgedMembers::AllBut(kept), PurgedMembers::Listed(others)) => others.iter().all(|name| !holds(kept, name)),
            (PurgedMembers::AllBut(kept), PurgedMembers::AllBut(others)) => includes(others, kept),
        }
    }

    /// These without the attributes `filtered`, `None` where nothing else is listed and
    /// for the entity itself, which goes whole.
    pub(super) fn but(&self, filtered: &[PurgedName]) -> Option<PurgedMembers> {
        match self {
            PurgedMembers::Entity => None,
            PurgedMembers::Listed(names) => {
                let others: Vec<PurgedName> = names.iter().filter(|name| !holds(filtered, name)).cloned().collect(); // clone: the purge of `filtered` keeps the list it is taken from
                (!others.is_empty()).then_some(PurgedMembers::Listed(others))
            }
            PurgedMembers::AllBut(kept) => Some(PurgedMembers::AllBut(kept.iter().chain(filtered).cloned().collect())), // clone: the purge owns the names it writes
        }
    }

    /// The same, each attribute by its IRI.
    pub(super) fn in_full(self) -> PurgedMembers {
        match self {
            PurgedMembers::Entity => PurgedMembers::Entity,
            PurgedMembers::Listed(names) => PurgedMembers::Listed(in_full(names)),
            PurgedMembers::AllBut(kept) => PurgedMembers::AllBut(in_full(kept)),
        }
    }

    /// The parameter these are written as, `None` for the entity itself.
    pub(super) fn parameter(&self) -> Option<(ForwardedParameter, String)> {
        let list = |names: &[PurgedName]| names.iter().map(|name| name.spelled.as_str()).collect::<Vec<_>>().join(",");
        match self {
            PurgedMembers::Entity => None,
            PurgedMembers::Listed(names) => Some((ForwardedParameter::Drop, list(names))),
            PurgedMembers::AllBut(names) => Some((ForwardedParameter::Keep, list(names))),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::forwarded_query::purged_members::{PurgedMembers, PurgedName};

    #[test]
    fn members_include_others_that_all_go_with_them() {
        // Each list spells its names its own way, and they are compared by what they mean.
        let names = |names: &[&str]| {
            let named = |(at, name): (usize, &&str)| PurgedName {
                iri: name.parse().expect("a valid name"),
                spelled: format!("term{at}").parse().expect("a valid name"),
            };
            names.iter().enumerate().map(named).collect::<Vec<_>>()
        };
        let listed = |listed: &[&str]| PurgedMembers::Listed(names(listed));
        let all_but = |kept: &[&str]| PurgedMembers::AllBut(names(kept));
        for (members, others, are_included) in [
            (PurgedMembers::Entity, PurgedMembers::Entity, true),
            (PurgedMembers::Entity, all_but(&[]), true),
            (all_but(&[]), PurgedMembers::Entity, false),
            (listed(&["brand"]), PurgedMembers::Entity, false),
            (listed(&["brand", "speed"]), listed(&["speed"]), true),
            (listed(&["speed"]), listed(&["speed", "brand"]), false),
            (listed(&["speed"]), all_but(&["brand"]), false),
            (all_but(&["brand"]), listed(&["speed"]), true),
            (all_but(&["brand"]), listed(&["speed", "brand"]), false),
            (all_but(&["brand"]), all_but(&["brand", "speed"]), true),
            (all_but(&["brand", "speed"]), all_but(&["brand"]), false),
        ] {
            assert_eq!(members.include(&others), are_included, "{members:?} {others:?}");
        }
    }
}
