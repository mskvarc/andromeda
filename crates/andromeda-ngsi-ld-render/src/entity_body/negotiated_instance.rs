//! The `Property` a clause 4.15 `lang` filter answers a top-level
//! `LanguageProperty` as, in a reified representation.

use crate::{
    entity_body::{
        common_members::{serialize_common_members, serialize_present, serialize_sub_attributes},
        family_value::FamilyValue,
        reified_instance::ReifiedInstance,
        reified_member::Reification,
    },
    language_negotiation::NegotiatedEntry,
};
use andromeda_ngsi_ld_lexicon::{attribute_null_encoding::NullEncoding, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::attribute::language_property::{LanguageMapKey, LanguageMapValue};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// The `Property` a negotiated `LanguageProperty` is answered as (clause 4.15):
/// the selected text as its value, the tag as `lang`, the text it had before
/// the change as its `previousValue`, and every member it shares with a
/// Property, as far as the version fallback keeps a Property's. Its
/// `valueType` is the one member left out: Table 5.2.32-1 makes it the datatype
/// of the `languageMap`, which the Property doesn't carry.
///
/// A deletion is a Property holding the NGSI-LD Null in no language, which is
/// what the conversion makes of the language map clause 4.5.18.2 encodes a
/// deleted `LanguageProperty` with, `{"@none": "urn:ngsi-ld:null"}`, so an
/// attribute keeps one family over the instances of an answer.
pub(crate) struct NegotiatedInstance<'a> {
    /// The value answered.
    value: NegotiatedValue<'a>,
    /// The tag the text is keyed by, or `@none`.
    lang: &'a LanguageMapKey,
    /// The language property, with what is reported of it.
    instance: ReifiedInstance<'a>,
}

/// The value a converted `LanguageProperty` holds.
enum NegotiatedValue<'a> {
    /// The text the filter selected.
    Text(&'a LanguageMapValue),
    /// The Null of a deletion a notification reports.
    Deleted(NullEncoding),
}

impl<'a> NegotiatedInstance<'a> {
    /// The Property `instance` is answered as, or `None` for one the walk
    /// converts nothing of.
    pub(crate) fn of(instance: ReifiedInstance<'a>) -> Option<NegotiatedInstance<'a>> {
        let family = instance.attribute.attribute_type();
        let converted = instance.walk.converted_family(family);
        if converted != family
            && let Some(null) = instance.report.null(converted)
        {
            return Some(NegotiatedInstance {
                value: NegotiatedValue::Deleted(null),
                lang: &LanguageMapKey::None,
                instance,
            });
        }
        let NegotiatedEntry { lang, value } = instance.walk.negotiated(instance.attribute)?;
        Some(NegotiatedInstance {
            value: NegotiatedValue::Text(value),
            lang,
            instance,
        })
    }

    /// The text the property was answered with before the change.
    fn previous(&self) -> Option<FamilyValue<'a>> {
        self.instance.previous_member(AttributeType::Property, Some(self.lang))
    }
}

impl Serialize for NegotiatedInstance<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let ReifiedInstance {
            attribute,
            reification,
            walk,
            report,
            ..
        } = self.instance;
        let common = attribute.common();
        let mut object = serializer.serialize_map(None)?;
        if reification == Reification::Normalized {
            object.serialize_entry(keyword::TYPE_ALIAS, &AttributeType::Property)?;
        }
        match self.value {
            NegotiatedValue::Text(text) => object.serialize_entry(compact_properties::VALUE, text)?,
            NegotiatedValue::Deleted(null) => object.serialize_entry(compact_properties::VALUE, &null)?,
        }
        object.serialize_entry(compact_properties::LANG, self.lang)?;
        serialize_present(&mut object, compact_properties::PREVIOUS_VALUE, self.previous())?;
        serialize_common_members(&mut object, common, report.deleted_at, |member| {
            walk.keeps_instance_member(AttributeType::Property, member)
        })?;
        serialize_sub_attributes(&mut object, &common.sub_attributes, reification, walk.nested())?;
        object.end()
    }
}
