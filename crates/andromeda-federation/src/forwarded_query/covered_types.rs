//! The part of a client's types one information block covers (clauses 4.17, 4.3.6.1 and 5.12).

use crate::{error::FederationError, federation_invariant::FederationInvariant, forwarded_names::ForwardedNames};
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_model::{entity_info::EntityInfo, registration::info::RegistrationInfo};
use andromeda_ngsi_ld_query::{name_stage::Written, type_selection::TypeSelection};

/// One alternative of a type selection a block covers: a type, or several an entity
/// carries together.
#[derive(Debug, Clone)]
pub(super) struct CoveredAlternative {
    /// The IRIs the block registers its types by.
    iris: Vec<EntityTypeName>,
    /// Their names in the forwarding context.
    spelled: Vec<EntityTypeName>,
}

impl CoveredAlternative {
    /// Whether `entry` registers entities of the alternative: its types satisfy it as
    /// a clause 4.17 selector, which a conjunction asks to name every one.
    fn is_registered_by(&self, entry: &EntityInfo) -> bool {
        self.iris.iter().all(|iri| entry.type_.names().contains(iri))
    }
}

/// The types an entity a request selects carries, by their IRIs: all of one alternative,
/// or any where there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SelectedTypes(pub(super) Vec<Vec<EntityTypeName>>);

impl SelectedTypes {
    /// Whether an entity that carries `types` is one of them.
    pub(super) fn are_carried_by(&self, types: &[EntityTypeName]) -> bool {
        self.0.is_empty() || self.0.iter().any(|together| together.iter().all(|iri| types.contains(iri)))
    }
}

/// The types a request narrowed to one block names.
#[derive(Debug, Clone)]
pub(super) enum CoveredTypes {
    /// The client's selection as it is: the wildcard, a lone conjunction, or any
    /// selection at a block that registers no entity.
    Whole {
        /// The selection, spelled in the forwarding context.
        selection: TypeSelection<Written>,
        /// The IRIs of the types an entity of it carries together, none for the
        /// wildcard. An entry registers such an entity by any of them.
        conjunction: Vec<EntityTypeName>,
    },
    /// These alternatives, any of which an entity may be of.
    Each(Vec<CoveredAlternative>),
}

impl CoveredTypes {
    /// The part of the client's type selector the block covers, or `None` when it
    /// covers none of it.
    ///
    /// An alternation is narrowed to the alternatives an entry registers, matching the
    /// registration selection exactly (clause 5.12). The wildcard and a lone
    /// conjunction are forwarded whole, because removing a member would change what
    /// they select rather than restrict it.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a client type cannot be expanded
    /// against the request context, and [`FederationError::Internal`] when a type
    /// does not spell as a name in the forwarding context.
    pub(super) async fn of_client(
        entity_type: &TypeSelection<Written>,
        block: &RegistrationInfo,
        names: &ForwardedNames<'_>,
    ) -> Result<Option<CoveredTypes>, FederationError> {
        let conjunctions: Vec<&[EntityTypeName]> = match entity_type {
            TypeSelection::Alternatives(alternatives) if block.entities.is_some() => alternatives.iter().collect(),
            TypeSelection::Alternatives(_) | TypeSelection::Wildcard => Vec::new(),
        };
        let together: &[EntityTypeName] = match conjunctions.as_slice() {
            [] => &[],
            [lone] if lone.len() > 1 => lone,
            [_, ..] => return covered_alternatives(&conjunctions, block, names).await,
        };
        let mut conjunction = Vec::with_capacity(together.len());
        for name in together {
            conjunction.push(expanded(name, names).await?);
        }
        Ok(Some(CoveredTypes::Whole {
            selection: names.type_selection(entity_type).await?,
            conjunction,
        }))
    }

    /// Every distinct type `block` registers, for a client that named none.
    ///
    /// Registered types are stored expanded; each is compacted through the
    /// forwarding context to the term a source recognises, falling back to the full
    /// IRI a context cannot shorten.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when a type does not spell as a name
    /// in the forwarding context.
    pub(super) fn registered(block: &RegistrationInfo, names: &ForwardedNames<'_>) -> Result<CoveredTypes, FederationError> {
        let mut registered: Vec<CoveredAlternative> = Vec::new();
        for iri in block.entities.iter().flatten().flat_map(|entry| entry.type_.names()) {
            if registered.iter().any(|known| known.iris.contains(iri)) {
                continue;
            }
            registered.push(CoveredAlternative {
                spelled: vec![names.compact_type(iri)?],
                iris: vec![iri.clone()], // clone: the types outlive the block they are read from
            });
        }
        Ok(CoveredTypes::Each(registered))
    }

    /// Whether `entry` registers entities of the types (clause 5.12).
    pub(super) fn are_registered_by(&self, entry: &EntityInfo) -> bool {
        match self {
            CoveredTypes::Whole { conjunction, .. } => conjunction.is_empty() || conjunction.iter().any(|iri| entry.type_.names().contains(iri)),
            CoveredTypes::Each(alternatives) => alternatives.iter().any(|alternative| alternative.is_registered_by(entry)),
        }
    }

    /// The types one of `entries` registers and none of `others` does, `None` where
    /// there is none. A selection that is forwarded whole is taken as one type.
    pub(super) fn registered_apart(&self, entries: &[&EntityInfo], others: &[&EntityInfo]) -> Option<CoveredTypes> {
        match self {
            CoveredTypes::Whole { .. } => {
                let is_registered = |entries: &[&EntityInfo]| entries.iter().any(|entry| self.are_registered_by(entry));
                (is_registered(entries) && !is_registered(others)).then(|| self.clone()) // clone: each selection of the block names the types itself
            }
            CoveredTypes::Each(alternatives) => {
                let is_registered = |entries: &[&EntityInfo], alternative: &CoveredAlternative| entries.iter().any(|entry| alternative.is_registered_by(entry));
                let apart: Vec<CoveredAlternative> = alternatives
                    .iter()
                    .filter(|alternative| is_registered(entries, alternative) && !is_registered(others, alternative))
                    .cloned()
                    .collect();
                (!apart.is_empty()).then_some(CoveredTypes::Each(apart))
            }
        }
    }

    /// The types by the key `of` gives each, those of one key together and those of none
    /// left out. A selection that is forwarded whole is taken as one type.
    pub(super) fn grouped_by<K: PartialEq>(&self, of: impl Fn(&CoveredTypes) -> Option<K>) -> Vec<(K, CoveredTypes)> {
        let alternatives = match self {
            CoveredTypes::Whole { .. } => return of(self).map(|key| (key, self.clone())).into_iter().collect(), // clone: the group names the types itself
            CoveredTypes::Each(alternatives) => alternatives,
        };
        let mut groups: Vec<(K, Vec<CoveredAlternative>)> = Vec::new();
        for alternative in alternatives {
            let Some(key) = of(&CoveredTypes::Each(vec![alternative.clone()])) else {
                continue;
            };
            match groups.iter_mut().find(|(known, _)| *known == key) {
                Some((_, alike)) => alike.push(alternative.clone()),
                None => groups.push((key, vec![alternative.clone()])),
            }
        }
        groups.into_iter().map(|(key, alike)| (key, CoveredTypes::Each(alike))).collect()
    }

    /// The types as one selector, the single type or the alternation of the several
    /// (clause 4.17), `None` for no type, beside the IRIs of the types an entity it
    /// selects carries.
    pub(super) fn into_selection(self) -> (Option<TypeSelection<Written>>, SelectedTypes) {
        match self {
            CoveredTypes::Whole { selection, conjunction } => {
                let selected = if conjunction.is_empty() { Vec::new() } else { vec![conjunction] };
                (Some(selection), SelectedTypes(selected))
            }
            CoveredTypes::Each(alternatives) => {
                let (iris, spelled) = alternatives.into_iter().map(|covered| (covered.iris, covered.spelled)).unzip();
                (TypeSelection::of_alternatives(spelled), SelectedTypes(iris))
            }
        }
    }
}

/// Those of the alternatives `conjunctions` that `block` registers, `None` when it
/// registers none.
///
/// # Errors
///
/// As [`CoveredTypes::of_client`].
async fn covered_alternatives(
    conjunctions: &[&[EntityTypeName]],
    block: &RegistrationInfo,
    names: &ForwardedNames<'_>,
) -> Result<Option<CoveredTypes>, FederationError> {
    let mut covered = Vec::new();
    for conjunction in conjunctions {
        let mut alternative = CoveredAlternative {
            iris: Vec::with_capacity(conjunction.len()),
            spelled: Vec::with_capacity(conjunction.len()),
        };
        for name in *conjunction {
            alternative.iris.push(expanded(name, names).await?);
            alternative.spelled.push(names.entity_type(name).await?);
        }
        if block.entities.iter().flatten().any(|entry| alternative.is_registered_by(entry)) {
            covered.push(alternative);
        }
    }
    Ok((!covered.is_empty()).then_some(CoveredTypes::Each(covered)))
}

/// The IRI the request context expands the client's type `name` to.
///
/// # Errors
///
/// As [`CoveredTypes::of_client`].
async fn expanded(name: &EntityTypeName, names: &ForwardedNames<'_>) -> Result<EntityTypeName, FederationError> {
    let iri = names.resolver().expand_type(name.as_str()).await?;
    iri.as_str()
        .parse()
        .map_err(|error| FederationError::from(FederationInvariant::ForwardedName(error)))
}
