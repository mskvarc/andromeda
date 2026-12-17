//! Which attribute families the specification defines a `unitCode` member for.

use crate::attribute_type::AttributeType;
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// Whether one attribute family may carry a `unitCode` member.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnitCodeAdmission {
    /// The family defines a `unitCode` member (clause 4.5.2).
    Admitted,
    /// The family is defined without one, so a `unitCode` on it is invalid input.
    Forbidden,
}

/// The `unitCode` admission of one attribute family.
///
/// Clauses 4.5.3 (Relationship), 4.5.18 (`LanguageProperty`), 4.5.20
/// (`VocabProperty`) and 4.5.24 (`JsonProperty`) each state that `unitCode` shall
/// never be present, and a `ListRelationship` is a list of relationship targets
/// under the same rule. Their values are not quantities: a unit on them names
/// nothing the broker could store or render back, so the write is refused
/// rather than silently stripped.
///
/// The family's reserved members are the one list of what each family defines.
#[must_use]
pub fn unit_code_admission(attribute_type: AttributeType) -> UnitCodeAdmission {
    if attribute_type.defines_member(compact_properties::UNIT_CODE) {
        UnitCodeAdmission::Admitted
    } else {
        UnitCodeAdmission::Forbidden
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_type::AttributeType,
        unit_code_admission::{UnitCodeAdmission, unit_code_admission},
    };

    /// Clauses 4.5.2.2, 4.7.3 and 4.5.21.2 give a Property, a `GeoProperty`
    /// and a `ListProperty` a unit; clauses 4.5.3.2, 4.5.18.2, 4.5.20.2 and
    /// 4.5.24.2 say it "shall never be present" on the others, and a
    /// `ListRelationship` lists relationship targets under the same rule.
    #[test]
    fn each_family_admits_a_unit_code_exactly_when_its_clause_allows_one() {
        for family in AttributeType::ALL {
            let expected = match family {
                AttributeType::Property | AttributeType::GeoProperty | AttributeType::ListProperty => UnitCodeAdmission::Admitted,
                AttributeType::Relationship
                | AttributeType::VocabProperty
                | AttributeType::LanguageProperty
                | AttributeType::JsonProperty
                | AttributeType::ListRelationship => UnitCodeAdmission::Forbidden,
            };
            pretty_assertions::assert_eq!(unit_code_admission(family), expected, "{family}");
        }
    }
}
