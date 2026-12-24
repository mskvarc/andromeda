//! The parts an entity held in more than one place is aggregated over at this broker (clause 5.7.4.4).
//!
//! Clause 5.7.4.4 renders the "aggregated values of Attribute instances" of the entity merged into S4. The parts the sources answered are always in it. This broker's own part is in it only when the local selection kept the entity. Whether or not entities are split, step S1 leaves out a part whose time series holds nothing of the window, and with it the types it names. Without split entities the value, geo and scope filters select S2 to S4 from the local entities before anything is merged, so a local part that failed them is no part of the merged entity either, while with split entities every part is merged first and the filters are decided over the whole.

use crate::{
    split_narrowing::EntityRestriction,
    value_keys::{KeyInstances, ValueKeys},
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use std::collections::HashSet;

/// Whether this broker's own part of an entity is in the entity merged into S4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPart {
    /// The local instances of the entity are aggregated with the answered ones.
    Included,
    /// The local selection did not keep the entity, so its local instances are not aggregated; those of the attributes its aggregates are grouped by the value of still key the answered ones, and so does its Scope history where they are grouped by it. A local part no selector of the request admits keys nothing and is [`LocalPart::Excluded`].
    KeysAlone(KeyInstances),
    /// The local instances are left out: the local selection did not keep the entity, so only the answered parts make it.
    Excluded,
}

impl LocalPart {
    /// The local part of `entity_id` in an entity merged from the parts of `held`, the entities the local selection kept, and of the sources, its aggregates grouped by `keys` when it has value keys.
    #[must_use]
    pub fn of(entity_id: &Identifier, held: &HashSet<Identifier>, keys: Option<&ValueKeys>) -> LocalPart {
        if held.contains(entity_id) {
            return LocalPart::Included;
        }
        keys.map_or(LocalPart::Excluded, |keys| LocalPart::KeysAlone(keys.of_an_unselected_part))
    }
}

/// An entity a store aggregates over the instances it holds and the answered ones.
#[derive(Debug, Clone, Copy)]
pub struct MergedEntity<'e> {
    /// The entity.
    pub entity_id: &'e Identifier,
    /// The types every part of it names, which name it where the store holds none of it.
    pub entity_types: &'e [EntityTypeName],
    /// Whether the store's own instances of it join the aggregation.
    pub local: LocalPart,
    /// The rule its merged instances are kept by, where the filters are applied after the merge; `None` where every holder narrows its own part by them before it.
    pub restriction: Option<EntityRestriction<'e>>,
}

/// The parts one entity is aggregated over.
#[derive(Debug)]
pub struct EntityParts {
    /// The entity.
    pub entity_id: Identifier,
    /// Whether this broker's own instances of it join the aggregation.
    pub local: LocalPart,
    /// The documents the sources answered for it, in the order they came; one without an instance is of an entity its source selected and left none.
    pub answered: Vec<TemporalDocument>,
    /// The documents the sources answered of the attributes its aggregates are grouped by the value of, and of its Scope where they are grouped by that; none without such a key.
    pub keys: Vec<TemporalDocument>,
}
