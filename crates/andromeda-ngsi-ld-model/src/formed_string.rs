//! A string value held as the value it reads as, beside the form it is
//! written in.
//!
//! A `GeoProperty` `value` (`ngsi-ld:hasValue`, a core term with no type
//! mapping) written as a string, the clause 4.7.2 geometry string or the
//! NGSI-LD Null, is bare or a value object, as the context it is written under
//! has JSON-LD compaction write it (JSON-LD 1.1 API section 6.3.2). A value is
//! data, so it keeps its form and is written back, and expanded, as it was
//! written. The bare string under a default language expands tagged, and the
//! value object untagged. The Strings the data types define (`unitCode`,
//! `scope`) hold no form and are written bare.

use andromeda_ngsi_ld_representation::string_literal::StringForm;
use serde::Serialize;

/// A string member read as a `T`, in the form it is written in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FormedString<T> {
    /// Written as the bare string.
    Bare(T),
    /// Written as a value object holding the string under `@value`.
    ValueObject {
        /// What the string reads as.
        #[serde(rename = "@value")]
        value: T,
    },
}

impl<T> FormedString<T> {
    /// `value`, written in `form`.
    #[must_use]
    pub const fn new(value: T, form: StringForm) -> FormedString<T> {
        match form {
            StringForm::Bare => FormedString::Bare(value),
            StringForm::ValueObject => FormedString::ValueObject { value },
        }
    }

    /// What the string reads as.
    #[must_use]
    pub const fn value(&self) -> &T {
        match self {
            FormedString::Bare(value) | FormedString::ValueObject { value } => value,
        }
    }

    /// The form the string is written in.
    #[must_use]
    pub const fn form(&self) -> StringForm {
        match self {
            FormedString::Bare(_) => StringForm::Bare,
            FormedString::ValueObject { .. } => StringForm::ValueObject,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::formed_string::FormedString;
    use andromeda_ngsi_ld_representation::string_literal::StringForm;
    use cefact_units::UnitCode;
    use sonic_rs::json;

    #[test]
    fn a_bare_string_is_written_bare() {
        let code = FormedString::new(UnitCode::Cel, StringForm::Bare);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&code)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            json!("CEL")
        );
        pretty_assertions::assert_eq!((code.value(), code.form()), (&UnitCode::Cel, StringForm::Bare));
    }

    /// JSON-LD 1.1 API section 6.3.2 writes the untagged string under a
    /// default language as a value object under the keyword itself.
    #[test]
    fn a_value_object_is_written_under_the_value_keyword() {
        let code = FormedString::new(UnitCode::Cel, StringForm::ValueObject);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&code)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            json!({"@value": "CEL"})
        );
        pretty_assertions::assert_eq!((code.value(), code.form()), (&UnitCode::Cel, StringForm::ValueObject));
    }
}
