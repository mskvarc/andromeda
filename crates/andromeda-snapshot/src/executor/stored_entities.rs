//! The entities the pages of a capture stored, with the types they named
//! (clauses 4.16 and 5.16.1.4).
//!
//! A page can be left with nothing of an entity but its `id` and types: the
//! query keeps none of the instances the page brought, or an earlier page stored
//! them. Written again, such an entity says nothing new unless the part that
//! came with this page names a type no other did.

use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use std::collections::HashMap;

/// The types stored of each entity whose pages are not all stored yet.
#[derive(Debug, Default)]
pub(super) struct StoredEntities(HashMap<Identifier, Vec<EntityTypeName>>);

impl StoredEntities {
    /// Leave out of `documents`, the next page, an entity an earlier page stored
    /// that this one adds neither an instance nor a type to, and remember the
    /// others.
    pub(super) fn keep_adding(&mut self, documents: &mut Vec<TemporalDocument>) {
        documents.retain(|document| {
            let Some(entity_id) = document.id() else {
                return true;
            };
            let met = self.0.contains_key(entity_id);
            // clone: the types outlive the page they were named on
            let types = self.0.entry(entity_id.clone()).or_default();
            let named = types.len();
            for name in document.types() {
                if !types.contains(name) {
                    types.push(name.clone()); // clone: the types outlive the page they were named on
                }
            }
            !met || document.instance_count() > 0 || types.len() > named
        });
    }

    /// Forget `entity_ids`, once every page of them is stored.
    pub(super) fn forget(&mut self, entity_ids: &[Identifier]) {
        for entity_id in entity_ids {
            self.0.remove(entity_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{identifier, vehicle},
        stored_entities::StoredEntities,
    };
    use pretty_assertions::assert_eq;

    /// Clause 4.16: a type the later part alone names is of the merged entity
    /// all the same.
    #[test]
    fn an_entity_is_stored_again_for_an_instance_or_a_type_alone() {
        let mut stored = StoredEntities::default();
        for (page, written) in [
            (vehicle(1, "Vehicle", &[], false), true),
            (vehicle(1, "Vehicle", &[], false), false),
            (vehicle(1, "Vehicle", &[3], false), true),
            (vehicle(1, "Car", &[], false), true),
            (vehicle(1, "Car", &[], false), false),
            (vehicle(2, "Vehicle", &[], false), true),
        ] {
            let mut documents = vec![page];
            stored.keep_adding(&mut documents);
            assert_eq!(!documents.is_empty(), written);
        }
        stored.forget(&[identifier(1)]);
        let mut again = vec![vehicle(1, "Vehicle", &[], false), vehicle(2, "Vehicle", &[], false)];
        stored.keep_adding(&mut again);
        assert_eq!(again, [vehicle(1, "Vehicle", &[], false)]);
    }
}
