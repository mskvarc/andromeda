//! Clause 4.3.6.1 makes the broker respect every constraint a registration declares when it forwards a request, and clause 4.3.6.3 makes each information block a self-contained coverage statement (an exclusive block names a single entity and its attributes, and a registration may carry several such blocks). A forwarded request therefore respects one block at a time, naming that block's entities, type and attributes, rather than the union of every block, which would ask a source for a cross-product of entities and attributes it never registered together.
//!
//! Registered type and attribute names are stored expanded (as IRIs). Two decisions turn on those names, and both go through the JSON-LD engine so they agree with the registration selection that reached here:
//!
//! - Coverage: a client's term is kept when its expanded IRI equals a block selector's stored type IRI or a declared attribute IRI, the same comparison the registration selection makes, so a selected block is narrowed consistently.
//! - Spelling: every name the forwarded request carries is written in the registration's forwarding context (the client's own terms reworded when that context is another one, clause 4.3.6.6), and a block's stored IRIs compacted to the term that context spells them with. A name the context abbreviates none of is forwarded as its full IRI, which a source still resolves (clause 4.5.1).

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_query::covered_types::{CoveredTypes, SelectedTypes},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_info::EntityInfo,
    registration::info::RegistrationInfo,
    registration_matching::registered_entities::{ids_registered_by, registered_ids},
};
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::Written, pattern::Pattern, type_selection::TypeSelection};
use indexmap::IndexSet;

/// The entity selection one block contributes to a forwarded request: the
/// identifiers, id pattern and type it narrows the client's selection to, or
/// supplies when the client constrained none of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct BlockSelection {
    /// The identifiers to write as `id`.
    pub(super) ids: Vec<Identifier>,
    /// The pattern to write as `idPattern`.
    pub(super) id_pattern: Option<Pattern>,
    /// The registered pattern the identifiers have to match beside `id_pattern`, for which
    /// a request has no place. Only a request that mustn't overreach has one.
    pub(super) within: Option<Pattern>,
    /// The type selector to write as `type`, spelled in the forwarding context.
    pub(super) entity_type: Option<TypeSelection<Written>>,
    /// The IRIs of the types an entity it selects carries.
    pub(super) types: SelectedTypes,
}

/// Whether a request may name entities the block it is narrowed to doesn't register, where
/// it can't tell them from the registered ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Overreach {
    /// It may: a read learns no more from it than the client asked for.
    Harmless,
    /// It may not: a purge deletes what it names (clause 4.3.6.1).
    Forbidden,
}

impl BlockSelection {
    /// The entity selections `block` contributes for one selector of the client's
    /// union (clause 5.2.33), none when the block covers none of the entities that
    /// selector asked for.
    ///
    /// The client's identifiers and types are narrowed to what the block covers.
    /// Where it named no identifier, the block supplies its own identifiers and
    /// patterns and its declared types, so a forwarded request always names the
    /// block's footprint even when the client's query was broader (clause 4.3.6.1).
    /// A request has one `idPattern`, so the client's stands for every pattern the
    /// block registers, any two of which clause 5.12 takes as matching.
    ///
    /// Where `overreach` is forbidden, the registered pattern stays beside the client's in
    /// [`within`](BlockSelection::within), and the identifiers the client named are named
    /// each with the types an entry registers it by.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a client type cannot be expanded
    /// against the request context, and [`FederationError::Internal`] when a
    /// type does not spell as a name in the forwarding context.
    pub(super) async fn of(
        block: &RegistrationInfo,
        selector: &EntityConstraint<Written>,
        overreach: Overreach,
        names: &ForwardedNames<'_>,
    ) -> Result<Vec<BlockSelection>, FederationError> {
        let ids = match selector.named_ids().filter(|ids| !ids.is_empty()) {
            Some(ids) => match covered_ids(ids, block) {
                Some(covered) => covered,
                None => return Ok(Vec::new()),
            },
            None => Vec::new(),
        };
        let types = match &selector.type_selection {
            Some(entity_type) => match CoveredTypes::of_client(entity_type, block, names).await? {
                Some(covered) => covered,
                None => return Ok(Vec::new()),
            },
            None => CoveredTypes::registered(block, names)?,
        };
        let pattern = selector.id_pattern.as_ref();
        Ok(match (block.entities.as_deref(), overreach) {
            (Some(entries), _) if ids.is_empty() => registered_selections(entries, &types, pattern, overreach),
            (Some(entries), Overreach::Forbidden) => named_selections(&entries.iter().collect::<Vec<_>>(), &types, &ids, pattern),
            (Some(_), Overreach::Harmless) | (None, _) => vec![BlockSelection::new(ids, pattern, None, types)],
        })
    }

    /// The selection of `ids`, `pattern` and `types`, held `within` a registered pattern.
    fn new(ids: Vec<Identifier>, pattern: Option<&Pattern>, within: Option<&Pattern>, types: CoveredTypes) -> BlockSelection {
        let (entity_type, types) = types.into_selection();
        BlockSelection {
            ids,
            id_pattern: pattern.cloned(), // clone: the selection outlives the client's query and the block
            within: within.cloned(),
            entity_type,
            types,
        }
    }
}

/// What one entry of a block narrows the identifiers of its types to, an `id`
/// before an `idPattern` beside it (clause 5.2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryIdentifiers<'b> {
    /// Nothing: it registers every entity of its types.
    Every,
    /// Its `id`.
    Named(&'b Identifier),
    /// Its `idPattern`.
    Matching(&'b Pattern),
    /// Its `idPattern` beside another one the client asked for.
    MatchingBoth {
        /// The client's.
        asked: &'b Pattern,
        /// Its own.
        registered: &'b Pattern,
    },
}

impl<'b> EntryIdentifiers<'b> {
    /// What `entry` narrows them to.
    const fn of(entry: &'b EntityInfo) -> EntryIdentifiers<'b> {
        match (&entry.id, &entry.id_pattern) {
            (Some(id), _) => EntryIdentifiers::Named(id),
            (None, Some(pattern)) => EntryIdentifiers::Matching(pattern),
            (None, None) => EntryIdentifiers::Every,
        }
    }

    /// What `entry` narrows those of a client's `pattern` to, `None` where it
    /// registers another entity by its `id` (clause 5.12). The client's pattern stands for
    /// the entry's own unless `overreach` is forbidden.
    fn under(entry: &'b EntityInfo, pattern: Option<&'b Pattern>, overreach: Overreach) -> Option<EntryIdentifiers<'b>> {
        let registered = EntryIdentifiers::of(entry);
        let Some(asked) = pattern else {
            return Some(registered);
        };
        match registered {
            EntryIdentifiers::Named(id) => asked.is_match(id.as_str()).then_some(registered),
            EntryIdentifiers::Matching(registered) if overreach == Overreach::Forbidden && registered != asked => {
                Some(EntryIdentifiers::MatchingBoth { asked, registered })
            }
            EntryIdentifiers::Every | EntryIdentifiers::Matching(_) => Some(EntryIdentifiers::Matching(asked)),
            EntryIdentifiers::MatchingBoth { .. } => Some(registered),
        }
    }

    /// Whether one request can carry both: identifiers are listed together, and a
    /// request has one `idPattern`.
    fn travel_together(&self, other: &EntryIdentifiers<'_>) -> bool {
        match self {
            EntryIdentifiers::Every => *other == EntryIdentifiers::Every,
            EntryIdentifiers::Named(_) => match other {
                EntryIdentifiers::Named(_) => true,
                EntryIdentifiers::Every | EntryIdentifiers::Matching(_) | EntryIdentifiers::MatchingBoth { .. } => false,
            },
            EntryIdentifiers::Matching(_) | EntryIdentifiers::MatchingBoth { .. } => self == other,
        }
    }
}

/// The selections `entries`, those of one block, contribute for `types` when the
/// client named no identifier, those of its `pattern` alone where it gave one.
///
/// Clause 5.12 matches an entry by its own type together with its own `id` or
/// `idPattern`, so the types are asked for apart where the entries narrow them
/// apart, and a type an entry leaves as wide as the client asked is narrowed by none
/// of the others.
fn registered_selections(entries: &[EntityInfo], types: &CoveredTypes, pattern: Option<&Pattern>, overreach: Overreach) -> Vec<BlockSelection> {
    let as_asked = pattern.map_or(EntryIdentifiers::Every, EntryIdentifiers::Matching);
    let mut groups: Vec<(EntryIdentifiers<'_>, Vec<&EntityInfo>)> = Vec::new();
    for entry in entries.iter().filter(|entry| types.are_registered_by(entry)) {
        let Some(identifiers) = EntryIdentifiers::under(entry, pattern, overreach) else {
            continue;
        };
        match groups.iter_mut().find(|(known, _)| known.travel_together(&identifiers)) {
            Some((_, alike)) => alike.push(entry),
            None => groups.push((identifiers, vec![entry])),
        }
    }
    let whole: Vec<&EntityInfo> = groups
        .iter()
        .filter(|(identifiers, _)| *identifiers == as_asked)
        .flat_map(|(_, alike)| alike)
        .copied()
        .collect();
    let mut selections = Vec::with_capacity(groups.len());
    for (identifiers, alike) in &groups {
        let others: &[&EntityInfo] = if *identifiers == as_asked { &[] } else { &whole };
        let Some(types) = types.registered_apart(alike, others) else {
            continue;
        };
        match *identifiers {
            EntryIdentifiers::Every => selections.push(BlockSelection::new(Vec::new(), None, None, types)),
            EntryIdentifiers::Matching(pattern) => selections.push(BlockSelection::new(Vec::new(), Some(pattern), None, types)),
            EntryIdentifiers::MatchingBoth { asked, registered } => {
                selections.push(BlockSelection::new(Vec::new(), Some(asked), Some(registered), types));
            }
            EntryIdentifiers::Named(_) => {
                let ids = named_ids(alike.iter().copied().filter(|entry| types.are_registered_by(entry)));
                match overreach {
                    Overreach::Harmless => selections.push(BlockSelection::new(ids, None, None, types)),
                    Overreach::Forbidden => selections.extend(named_selections(alike, &types, &ids, None)),
                }
            }
        }
    }
    selections
}

/// The selections `entries`, those of one block, contribute for `types` where only `ids`
/// are asked for: each type with those of them an entry registers it by.
///
/// A request lists identifiers and types apart, so one naming all of both would name an
/// entity of a type its identifier is registered for no entity of.
fn named_selections(entries: &[&EntityInfo], types: &CoveredTypes, ids: &[Identifier], pattern: Option<&Pattern>) -> Vec<BlockSelection> {
    let registered_by = |entity_type: &CoveredTypes| {
        let registering: Vec<&EntityInfo> = entries.iter().copied().filter(|entry| entity_type.are_registered_by(entry)).collect();
        let named: Vec<Identifier> = ids_registered_by(&registering, ids.iter()).cloned().collect(); // clone: each selection lists its identifiers itself
        (!named.is_empty()).then_some(named)
    };
    let groups = types.grouped_by(registered_by).into_iter();
    groups.map(|(ids, types)| BlockSelection::new(ids, pattern, None, types)).collect()
}

/// The identifiers `entries` name, each once.
fn named_ids<'b>(entries: impl Iterator<Item = &'b EntityInfo>) -> Vec<Identifier> {
    let ids: IndexSet<&Identifier> = entries.filter_map(|entry| entry.id.as_ref()).collect();
    ids.into_iter().cloned().collect() // clone: the selection outlives the block it is read from
}

/// The attribute list a block contributes to a forwarded request.
pub(super) enum AttrCoverage {
    /// Write these attribute names as `attrs`, spelled in the forwarding
    /// context.
    Write(Vec<AttributeName>),
    /// Write no `attrs` parameter: the block constrains no attribute and the
    /// client asked for none, or its attribute filter was dropped for split
    /// entities (clause 5.7.2.4).
    Omit,
    /// The block declares attribute names and none of the ones the client asked
    /// for is among them, so the block covers nothing the client requested.
    Uncovered,
}

/// The attributes `block` contributes for a client that asked for `client_attrs`.
///
/// When the block declares names, the client's attributes are narrowed to them,
/// or, when the client asked for none, the block's declared names are sent
/// on their own, because they are a registration constraint rather than a
/// client filter (clause 4.3.6.1). A block declaring no names forwards the
/// client's attributes, or nothing when the client named none. Every name is
/// spelled in the forwarding context (clause 4.3.6.6).
///
/// # Errors
///
/// Returns [`FederationError::JsonLd`] when a client attribute cannot be
/// expanded against the request context, and [`FederationError::Internal`]
/// when an attribute does not spell as a name in the forwarding context.
pub(super) async fn block_attrs(
    block: &RegistrationInfo,
    client_attrs: Option<&[AttributeName]>,
    names: &ForwardedNames<'_>,
) -> Result<AttrCoverage, FederationError> {
    let declared = block.attribute_names().collect::<Vec<_>>();
    match client_attrs.filter(|attrs| !attrs.is_empty()) {
        Some(attrs) => {
            let kept = if declared.is_empty() {
                attrs.to_vec()
            } else {
                covered_attrs(attrs, &declared, names).await?
            };
            if kept.is_empty() {
                return Ok(AttrCoverage::Uncovered);
            }
            let mut spelled = Vec::with_capacity(kept.len());
            for attribute in &kept {
                spelled.push(names.attr(attribute).await?);
            }
            Ok(AttrCoverage::Write(spelled))
        }
        None if declared.is_empty() => Ok(AttrCoverage::Omit),
        // The block's declared names are stored expanded; a source expects the
        // compact term the forwarding context uses, falling back to the full
        // IRI a context cannot shorten.
        None => {
            let mut spelled = Vec::with_capacity(declared.len());
            for name in declared {
                spelled.push(names.compact_attr(name)?);
            }
            Ok(AttrCoverage::Write(spelled))
        }
    }
}

/// The identifiers among `ids` this block covers, or `None` when it covers none.
fn covered_ids(ids: &[Identifier], block: &RegistrationInfo) -> Option<Vec<Identifier>> {
    let covered: Vec<Identifier> = registered_ids(block, ids.iter()).cloned().collect();
    (!covered.is_empty()).then_some(covered)
}

/// The attributes the client asked for that this block declares, kept in the
/// client's own spelling.
///
/// Each client attribute is expanded to its IRI through the request context and
/// kept when a declared attribute IRI equals it. The declared names are stored
/// expanded, so this is an exact IRI comparison (the same one that selected
/// the registration) rather than a guess at the client's term (clause
/// 4.3.6.1).
async fn covered_attrs(client_attrs: &[AttributeName], declared: &[&AttributeName], names: &ForwardedNames<'_>) -> Result<Vec<AttributeName>, FederationError> {
    let mut covered = Vec::new();
    for attribute in client_attrs {
        let iri = names.resolver().expand_attr(attribute.as_str()).await?;
        if declared.iter().any(|name| name.as_str() == iri.as_str()) {
            covered.push(attribute.clone());
        }
    }
    Ok(covered)
}

#[cfg(test)]
mod tests {
    use crate::forwarded_query::block_footprint::covered_ids;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;
    use sonic_rs::json;

    fn uri(value: &str) -> Identifier {
        value.parse().expect("valid URI")
    }

    /// Clause 5.2.8: the registered `id` decides, so the pattern beside it does
    /// not widen the identifiers a forwarded request names.
    #[test]
    fn a_block_naming_id_and_pattern_covers_only_that_id() {
        let block: RegistrationInfo = sonic_rs::from_value(&json!({
            "entities": [{"type": "https://example.org/Vehicle", "id": "urn:ngsi-ld:Vehicle:7", "idPattern": "urn:ngsi-ld:Vehicle:.*"}]
        }))
        .expect("information parses");
        let seven = uri("urn:ngsi-ld:Vehicle:7");
        pretty_assertions::assert_eq!(covered_ids(&[uri("urn:ngsi-ld:Vehicle:1"), seven.clone()], &block), Some(vec![seven]));
        pretty_assertions::assert_eq!(covered_ids(&[uri("urn:ngsi-ld:Vehicle:1")], &block), None);
    }
}
