//! The `GeoProperty` attribute family (ETSI GS CIM 009 clause 5.2.7).

use crate::{
    attribute::{common_fields::CommonAttributeFields, geo_property_value::GeoPropertyValue, value_member::ValueMember},
    formed_string::FormedString,
};
use andromeda_ngsi_ld_lexicon::coerced_term::CoercedTerm;
use cefact_units::UnitCode;
use serde::Serialize;
use serde_with::skip_serializing_none;

/// NGSI-LD `GeoProperty` representation (ETSI GS CIM 009 clause 5.2.7).
#[skip_serializing_none]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoProperty {
    /// The geometry, held and serialised as `GeoJSON` per RFC 7946 whether it
    /// was written as an object or as the clause 4.7.2 string, or the NGSI-LD
    /// Null of a deleted geometry.
    #[serde(skip_serializing_if = "ValueMember::is_redefined")]
    pub value: ValueMember<GeoPropertyValue>,
    /// Measurement unit code: clause 4.7.3 treats a `GeoProperty` carrying
    /// further members as an ordinary Property, which has the `unitCode` of
    /// clause 4.5.2.2.
    pub unit_code: Option<FormedString<UnitCode>>,
    /// Optional JSON-LD datatype for `value`.
    pub value_type: Option<CoercedTerm>,
    /// Previous geometry value emitted in notifications when `showChanges` is active.
    pub previous_value: Option<GeoPropertyValue>,
    /// Members shared with every other attribute family.
    #[serde(flatten)]
    pub common: CommonAttributeFields,
}
