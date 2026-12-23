//! The previous member an instance is written with under `showChanges`: the
//! value it had before the change, as the family it is answered as writes it.
//!
//! A `lang` filter converts a `LanguageProperty` to a Property (clause 4.15),
//! and the value a Property had before the change is its `previousValue`
//! (clause 4.5.2.2), so the language map before the change is converted as the
//! current one is.

use crate::{
    entity_body::{family_value::FamilyValue, notified_member::previous_value_of, reified_instance::ReifiedInstance},
    language_negotiation::previous_entry,
};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_model::attribute::{
    instance::Attribute,
    language_property::{LanguageMap, LanguageMapKey},
};

impl<'a> ReifiedInstance<'a> {
    /// The previous member the instance is written with when it is answered as
    /// `family` and, for a converted `LanguageProperty`, in the language
    /// `answered`: the one a notification reports, or else the one the instance
    /// carries.
    ///
    /// A reported previous instance gives its value only when it is answered
    /// with the value member of `family`: clause 5.6.19 lets a change replace
    /// an attribute's family, and each family prohibits the other families'
    /// previous members (clauses 4.5.2.2 and 4.5.21.2), so a value in another
    /// family's spelling is no previous value of this one.
    pub(crate) fn previous_member(&self, family: AttributeType, answered: Option<&LanguageMapKey>) -> Option<FamilyValue<'a>> {
        self.report
            .previous
            .and_then(|previous| self.reported_previous(previous, family, answered))
            .or_else(|| self.carried_previous(family, answered))
            .map(|previous| previous.written_as(self.walk.written_family(family)))
    }

    /// The value `previous`, the instance before the change, gives.
    fn reported_previous(&self, previous: &'a Attribute, family: AttributeType, answered: Option<&LanguageMapKey>) -> Option<FamilyValue<'a>> {
        let map = match previous {
            Attribute::LanguageProperty(language_property) => language_property.language_map.read(),
            Attribute::Property(_)
            | Attribute::Relationship(_)
            | Attribute::VocabProperty(_)
            | Attribute::GeoProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListProperty(_)
            | Attribute::ListRelationship(_) => None,
        };
        self.previous_text(map, family, answered)
            .or_else(|| previous_value_of(previous, family).map(|previous| FamilyValue::current(previous, self.reification)))
    }

    /// The value the previous member the instance itself carries gives, as a
    /// relayed notification's does.
    fn carried_previous(&self, family: AttributeType, answered: Option<&LanguageMapKey>) -> Option<FamilyValue<'a>> {
        match self.attribute {
            Attribute::LanguageProperty(language_property) if family == AttributeType::Property => {
                self.previous_text(language_property.previous_language_map.as_ref(), family, answered)
            }
            Attribute::LanguageProperty(_)
            | Attribute::Property(_)
            | Attribute::Relationship(_)
            | Attribute::VocabProperty(_)
            | Attribute::GeoProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListProperty(_)
            | Attribute::ListRelationship(_) => FamilyValue::previous(self.attribute, self.reification),
        }
    }

    /// The text the `lang` filter converts `map`, a language map before the
    /// change, to for an instance answered as a Property; `None` without a
    /// filter and for every other family.
    fn previous_text(&self, map: Option<&'a LanguageMap>, family: AttributeType, answered: Option<&LanguageMapKey>) -> Option<FamilyValue<'a>> {
        let filter = self.walk.language_filter.filter(|_| family == AttributeType::Property)?;
        previous_entry(map?, filter, answered).map(|entry| FamilyValue::Text(entry.value))
    }
}
