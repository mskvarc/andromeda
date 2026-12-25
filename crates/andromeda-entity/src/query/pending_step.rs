//! The objects the hops of a filter name in the entities they have reached, each
//! still to be read (clause 4.9), and the targets they are.

use crate::port::linked_target::LinkedTarget;
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    filter::{Filter, reading::source_held_targets::TargetHolders},
    name_stage::Expanded,
};
use andromeda_ngsi_ld_query_evaluation::{
    q::hop_steps::{hop_chains, hop_steps},
    queried_entity::{attribute_reading::QueriedEntity, linked_entities::TargetDeclaration},
};
use indexmap::IndexMap;

/// One object still to be read.
pub(crate) struct PendingStep {
    /// The entity it names.
    id: Identifier,
    /// The types its Relationship declares it of, none without an
    /// `objectType`.
    object_types: Vec<EntityTypeName>,
    /// The chain of Relationships it was reached along, by its place among
    /// those gathered.
    chain: usize,
    /// How many Relationships of the chain have been crossed to reach it.
    crossed: usize,
}

impl PendingStep {
    /// What the Relationship says of the entity it names.
    pub(crate) const fn declaration(&self) -> TargetDeclaration {
        if self.object_types.is_empty() {
            TargetDeclaration::Undeclared
        } else {
            TargetDeclaration::Internal
        }
    }

    /// The entity it names.
    pub(crate) const fn id(&self) -> &Identifier {
        &self.id
    }

    /// The entity it names, with the types its Relationship declares it of.
    pub(crate) const fn target(&self) -> (&Identifier, &[EntityTypeName]) {
        (&self.id, self.object_types.as_slice())
    }

    /// Whether its chain, one of `chains`, crosses a further Relationship.
    pub(crate) fn goes_on(&self, chains: &[Vec<AttributeIri>]) -> bool {
        chains.get(self.chain).is_some_and(|chain| chain.len() > self.crossed + 1)
    }

    /// The steps its chain, one of `chains`, takes out of the entity it reaches
    /// among `linked`, none where it reaches none or the chain ends there.
    pub(crate) fn beyond(&self, chains: &[Vec<AttributeIri>], linked: &LinkedStates) -> Vec<PendingStep> {
        let reached: Option<(&Vec<AttributeIri>, &EntityState)> = chains.get(self.chain).zip(linked.reached(&self.id, self.declaration()));
        reached.map_or_default(|(chain, state)| steps_out(state, chain, self.chain, self.crossed + 1))
    }
}

/// The steps the hop across the Relationship of `chain`, the one at `place`, at
/// `crossed` takes out of `entity`, each object read as the identifier of the entity it
/// names; an object that is no identifier names none (clause 4.5.3). None when
/// the chain ends before.
pub(crate) fn steps_out<'a, E: QueriedEntity<'a>>(entity: E, chain: &[AttributeIri], place: usize, crossed: usize) -> Vec<PendingStep> {
    let Some(relationship) = chain.get(crossed) else {
        return Vec::new();
    };
    hop_steps(entity, relationship)
        .filter_map(|step| {
            Some(PendingStep {
                id: step.object.parse().ok()?,
                object_types: step.object_types,
                chain: place,
                crossed,
            })
        })
        .collect()
}

/// The first steps along `chains`, each outermost first, out of `roots`.
pub(crate) fn first_steps<'a, E: QueriedEntity<'a>>(roots: &[E], chains: &[Vec<AttributeIri>]) -> Vec<PendingStep> {
    chains
        .iter()
        .enumerate()
        .flat_map(|(place, chain)| roots.iter().flat_map(move |root| steps_out(*root, chain, place, 0)))
        .collect()
}

/// The Relationships each hop chain of `filter` crosses, outermost first.
pub(crate) fn chains_of(filter: &Filter<Expanded>) -> Vec<Vec<AttributeIri>> {
    hop_chains(filter)
        .into_iter()
        .map(|chain| chain.into_iter().cloned().collect()) // clone: the gathering outlives the borrow of the filter
        .collect()
}

/// Those of `named`, entities beside the types a Relationship declares each of, that
/// a context source may be asked for, each once with the types the store holds it of,
/// as `stored` gives them, and then those declared of it. One the store holds nothing
/// of is reached through an annotated Relationship alone (clause 4.5.23.1).
pub(crate) fn named_targets<'p, 's>(
    named: impl Iterator<Item = (&'p Identifier, &'p [EntityTypeName])>,
    stored: impl Fn(&Identifier) -> Option<&'s [EntityTypeName]>,
) -> Vec<LinkedTarget> {
    let mut targets: IndexMap<&Identifier, LinkedTarget> = IndexMap::new();
    for (id, declared) in named {
        let held = stored(id);
        if held.is_none() && declared.is_empty() {
            continue;
        }
        let target = targets.entry(id).or_insert_with(|| LinkedTarget {
            id: id.clone(), // clone: the target outlives what names it
            types: held.unwrap_or_default().to_vec(),
            holders: if held.is_some() {
                TargetHolders::StoreAndSources
            } else {
                TargetHolders::Sources
            },
        });
        for object_type in declared {
            if !target.types.contains(object_type) {
                target.types.push(object_type.clone()); // clone: the target outlives what names it
            }
        }
    }
    targets.into_values().collect()
}
