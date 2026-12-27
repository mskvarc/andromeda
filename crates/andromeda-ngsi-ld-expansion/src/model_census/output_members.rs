//! The output-only members of an instance, which a write may not carry and a
//! peer's document may.
//!
//! An answer nests Linked Entities under a Relationship's `entity` and a
//! `ListRelationship`'s `entityList` (clause 4.5.23), and a notification
//! reports the values an attribute held before the change (Table 5.2.14-1
//! `showChanges`). The JSON-LD processor expands them with the rest of the
//! document, so what a peer sent is counted with them: a previous value by the
//! rule of the value it is the previous one of, and a Linked Entity as an
//! entity is. One held under a term that redefines its core term is counted
//! with the other members held as written.

use crate::{
    error::ExpansionError,
    model_census::{
        ModelCensus,
        inline_entity::{refuse_inline_entity, typed_inline},
    },
    term_scope::TermScope,
    typed_walk::member_census,
};
use andromeda_ngsi_ld_model::attribute::{inline_entity::InlineEntity, instance::Attribute, one_or_many::OneOrMany};

/// Who wrote a document, which decides whether it may carry output-only
/// members.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DocumentOrigin {
    /// A Context Producer, whose writes carry none.
    Written,
    /// A peer, whose answers and notifications do.
    Received,
}

impl ModelCensus<'_> {
    /// Count the output-only members of `instance`, written under `name` in
    /// `parent` and read in `scope`, or refuse the instance of a write for an
    /// inline Linked Entity.
    pub(super) fn output_members(
        &self,
        parent: Option<&TermScope<'_>>,
        scope: Option<&TermScope<'_>>,
        name: &str,
        instance: &Attribute,
    ) -> Result<(), ExpansionError> {
        match self.origin {
            DocumentOrigin::Written => refuse_inline_entity(parent, name, typed_inline(instance), &instance.common().redefined),
            DocumentOrigin::Received => {
                self.previous(scope, instance)?;
                self.linked_entities(linked(instance))
            }
        }
    }

    /// Count the value `instance`, read in `scope`, held before the change a
    /// notification reports.
    fn previous(&self, scope: Option<&TermScope<'_>>, instance: &Attribute) -> Result<(), ExpansionError> {
        match instance {
            Attribute::Property(property) => property.previous_value.as_ref().map_or(Ok(()), |value| self.literal(scope, value)),
            Attribute::Relationship(relationship) => self.admit(relationship.previous_object.as_ref().map_or(0, member_census::listed)),
            Attribute::VocabProperty(vocab_property) => self.admit(vocab_property.previous_vocab.as_ref().map_or(0, member_census::listed)),
            Attribute::LanguageProperty(language_property) => {
                self.admit(language_property.previous_language_map.as_ref().map_or(0, member_census::language_map))
            }
            Attribute::ListProperty(list_property) => list_property
                .previous_value_list
                .iter()
                .flatten()
                .try_for_each(|value| self.literal(scope, value)),
            Attribute::ListRelationship(list_relationship) => self.admit(list_relationship.previous_object_list.as_ref().map_or(0, member_census::object_list)),
            Attribute::GeoProperty(_) | Attribute::JsonProperty(_) => Ok(()),
        }
    }

    /// Count each of the Linked Entities `nested`.
    fn linked_entities(&self, nested: Option<&InlineEntity>) -> Result<(), ExpansionError> {
        nested.into_iter().flat_map(OneOrMany::iter).try_for_each(|entity| self.entity(entity))
    }
}

/// The Linked Entities `instance` nests.
const fn linked(instance: &Attribute) -> Option<&InlineEntity> {
    match instance {
        Attribute::Relationship(relationship) => relationship.entity.as_ref(),
        Attribute::ListRelationship(list_relationship) => list_relationship.entity_list.as_ref(),
        Attribute::Property(_)
        | Attribute::GeoProperty(_)
        | Attribute::VocabProperty(_)
        | Attribute::LanguageProperty(_)
        | Attribute::JsonProperty(_)
        | Attribute::ListProperty(_) => None,
    }
}
