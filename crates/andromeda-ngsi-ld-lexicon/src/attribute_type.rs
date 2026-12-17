//! NGSI-LD Attribute type enum (ETSI GS CIM 009 clause 5.2.4).

use crate::attribute_null_encoding::NullEncoding;
use andromeda_ngsi_ld_vocabulary::{
    compact::properties as compact_properties,
    expanded::{classes as expanded_classes, properties as expanded_properties},
    keyword,
};
use iri_rs::Iri;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString};

/// How the simplified representations carry one attribute value.
///
/// Clause 4.5.4 writes the simplified value of a `LanguageProperty`, a
/// `VocabProperty` and a `JsonProperty` as a one-member object naming its
/// value member, and every other family's value bare; clause 4.5.9 carries the
/// first element of each simplified temporal `[value, Temporal Property]` pair
/// the same way. Which of the two a family takes is fixed by the clauses rather
/// than by the value at hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimplifiedValueEncoding {
    /// The value stands alone: a Property or `GeoProperty` value, a
    /// Relationship object, and the ordered arrays of the two list families.
    Bare,
    /// The value is wrapped in a one-member object keyed by the family's value
    /// member, which clauses 4.5.4 and 4.5.9 require of `languageMap`, `json` and
    /// `vocab`.
    Wrapped,
}

/// The eight NGSI-LD attribute types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display, EnumString, strum::IntoStaticStr)]
pub enum AttributeType {
    /// A Property (clause 5.2.5).
    Property,
    /// A Relationship (clause 5.2.6).
    Relationship,
    /// A `GeoProperty` (clause 5.2.7).
    GeoProperty,
    /// A `VocabProperty` (clause 5.2.35).
    VocabProperty,
    /// A `LanguageProperty` (clause 5.2.32).
    LanguageProperty,
    /// A `JsonProperty` (clause 5.2.38).
    JsonProperty,
    /// A `ListProperty` (clause 5.2.36).
    ListProperty,
    /// A `ListRelationship` (clause 5.2.37).
    ListRelationship,
}

// `derive_more::AsRef` forwards to a struct field, and a fieldless enum has
// none; this forwards to the `IntoStaticStr` derive instead, so the rendering
// stays the one place `strum` already owns.
impl AsRef<str> for AttributeType {
    fn as_ref(&self) -> &str {
        <&'static str>::from(*self)
    }
}

/// The non-reified sub-Properties the core `@context` defines beside every
/// family's own members: `lang`, which a language-filtered answer adds
/// (clause 4.15).
const NON_REIFIED_SUB_PROPERTIES: [&str; 1] = [compact_properties::LANG];

/// Expands to the reserved compacted member names of one attribute type: the
/// type-specific names passed in, followed by the members every attribute
/// instance reserves whatever its type: `observedAt` and `expiresAt` (clause
/// 4.5.1), `datasetId` and `instanceId` (clause 4.5.5) and the system
/// attributes of clause 4.8. Each is a term the core `@context` defines as a
/// non-reified Property, which clause 4.5.1 bars as an Attribute name.
///
/// Written once and invoked once per [`AttributeType`] variant in
/// [`AttributeType::reserved_fields`], so the shared tail cannot drift between
/// the eight tables.
macro_rules! reserved_compact_members {
    ($($specific:expr),+ $(,)?) => {
        &[
            $($specific,)+
            compact_properties::OBSERVED_AT,
            compact_properties::EXPIRES_AT,
            compact_properties::DATASET_ID,
            compact_properties::INSTANCE_ID,
            compact_properties::CREATED_AT,
            compact_properties::MODIFIED_AT,
            compact_properties::DELETED_AT,
        ]
    };
}

impl AttributeType {
    /// Returns the expanded IRI for this attribute type as an [`Iri`].
    #[must_use]
    pub const fn iri(self) -> Iri<&'static str> {
        match self {
            Self::Property => expanded_classes::PROPERTY,
            Self::Relationship => expanded_classes::RELATIONSHIP,
            Self::GeoProperty => expanded_classes::GEO_PROPERTY,
            Self::VocabProperty => expanded_classes::VOCAB_PROPERTY,
            Self::LanguageProperty => expanded_classes::LANGUAGE_PROPERTY,
            Self::JsonProperty => expanded_classes::JSON_PROPERTY,
            Self::ListProperty => expanded_classes::LIST_PROPERTY,
            Self::ListRelationship => expanded_classes::LIST_RELATIONSHIP,
        }
    }

    /// Returns the expanded IRI for this attribute type as a static string slice.
    #[must_use]
    pub fn iri_str(self) -> &'static str {
        self.iri().into_inner()
    }

    /// Returns the expanded IRI of the value container for this attribute type
    /// as an [`Iri`].
    #[must_use]
    pub const fn value_key(self) -> Iri<&'static str> {
        match self {
            Self::Property | Self::GeoProperty => expanded_properties::VALUE,
            Self::Relationship => expanded_properties::OBJECT,
            Self::VocabProperty => expanded_properties::VOCAB,
            Self::LanguageProperty => expanded_properties::LANGUAGE_MAP,
            Self::JsonProperty => expanded_properties::JSON,
            Self::ListProperty => expanded_properties::VALUE_LIST,
            Self::ListRelationship => expanded_properties::OBJECT_LIST,
        }
    }

    /// Returns the expanded IRI of the value container as a static string slice.
    #[must_use]
    pub fn value_key_str(self) -> &'static str {
        self.value_key().into_inner()
    }

    /// Returns the compacted key of the value container for this attribute type.
    ///
    /// The same eight-way table as [`AttributeType::value_key`], spelled in the
    /// compacted terms clause 4.5.1 uses. A rendering works on compacted JSON
    /// and needs this one; an expansion or a store predicate needs the IRI.
    #[must_use]
    pub const fn compact_value_key(self) -> &'static str {
        match self {
            Self::Property | Self::GeoProperty => compact_properties::VALUE,
            Self::Relationship => compact_properties::OBJECT,
            Self::VocabProperty => compact_properties::VOCAB,
            Self::LanguageProperty => compact_properties::LANGUAGE_MAP,
            Self::JsonProperty => compact_properties::JSON,
            Self::ListProperty => compact_properties::VALUE_LIST,
            Self::ListRelationship => compact_properties::OBJECT_LIST,
        }
    }

    /// Returns the compacted previous-value key for showChanges support.
    #[must_use]
    pub const fn previous_key(self) -> &'static str {
        match self {
            Self::Relationship => compact_properties::PREVIOUS_OBJECT,
            Self::LanguageProperty => compact_properties::PREVIOUS_LANGUAGE_MAP,
            Self::JsonProperty => compact_properties::PREVIOUS_JSON,
            Self::VocabProperty => compact_properties::PREVIOUS_VOCAB,
            Self::ListRelationship => compact_properties::PREVIOUS_OBJECT_LIST,
            Self::ListProperty => compact_properties::PREVIOUS_VALUE_LIST,
            Self::Property | Self::GeoProperty => compact_properties::PREVIOUS_VALUE,
        }
    }

    /// Returns the compacted member the simplified temporal representation
    /// collapses this attribute type into (clause 4.5.9).
    ///
    /// Clause 4.5.9 gives every family exactly one member, whose value is an
    /// array of two-element `[value, Temporal Property]` arrays: `values` for a
    /// Property or a `GeoProperty`, `objects` for a Relationship,
    /// `languageMaps`, `jsons` and `vocabs` for their own families, and
    /// `valueLists` / `objectLists` for the two list families, never the
    /// generalized `values` / `objects` those specialize, since clauses
    /// 4.5.21.2 and 4.5.22.2 prohibit the generalization on them.
    ///
    /// The value inside each pair is read from
    /// [`AttributeType::compact_value_key`] and carried as
    /// [`AttributeType::simplified_value_encoding`] prescribes.
    #[must_use]
    pub const fn temporal_values_key(self) -> &'static str {
        match self {
            Self::Relationship => compact_properties::OBJECTS,
            Self::ListRelationship => compact_properties::OBJECT_LISTS,
            Self::LanguageProperty => compact_properties::LANGUAGE_MAPS,
            Self::JsonProperty => compact_properties::JSONS,
            Self::VocabProperty => compact_properties::VOCABS,
            Self::ListProperty => compact_properties::VALUE_LISTS,
            Self::Property | Self::GeoProperty => compact_properties::VALUES,
        }
    }

    /// Returns the expanded IRI of the clause 4.5.9 temporal-values member.
    ///
    /// The same eight-way table as [`AttributeType::temporal_values_key`],
    /// spelled as IRIs. The temporal write path stores expanded documents and
    /// needs this one; the renderer works on compacted JSON and needs the other.
    /// Keeping both here is what stops the read and write sides of the temporal
    /// store from disagreeing on which member a list family is held under.
    #[must_use]
    pub const fn expanded_temporal_values_key(self) -> Iri<&'static str> {
        match self {
            Self::Relationship => expanded_properties::OBJECTS,
            Self::ListRelationship => expanded_properties::OBJECT_LISTS,
            Self::LanguageProperty => expanded_properties::LANGUAGE_MAPS,
            Self::JsonProperty => expanded_properties::JSONS,
            Self::VocabProperty => expanded_properties::VOCABS,
            Self::ListProperty => expanded_properties::VALUE_LISTS,
            Self::Property | Self::GeoProperty => expanded_properties::VALUES,
        }
    }

    /// Returns the expanded temporal-values member as a static string slice.
    #[must_use]
    pub fn expanded_temporal_values_key_str(self) -> &'static str {
        self.expanded_temporal_values_key().into_inner()
    }

    /// Returns how the simplified representations of clauses 4.5.4 and 4.5.9
    /// carry this attribute type's value.
    #[must_use]
    pub const fn simplified_value_encoding(self) -> SimplifiedValueEncoding {
        match self {
            Self::LanguageProperty | Self::JsonProperty | Self::VocabProperty => SimplifiedValueEncoding::Wrapped,
            Self::Property | Self::GeoProperty | Self::Relationship | Self::ListProperty | Self::ListRelationship => SimplifiedValueEncoding::Bare,
        }
    }

    /// Returns the spelling of the NGSI-LD Null that deletes this attribute
    /// type's value (clause 4.5.0).
    #[must_use]
    pub const fn null_encoding(self) -> NullEncoding {
        match self {
            Self::ListProperty | Self::ListRelationship => NullEncoding::List,
            Self::LanguageProperty => NullEncoding::LanguageMap,
            Self::Property | Self::GeoProperty | Self::Relationship | Self::VocabProperty | Self::JsonProperty => NullEncoding::Uri,
        }
    }

    /// Returns the reserved compacted field names for this attribute type.
    #[must_use]
    pub const fn reserved_fields(self) -> &'static [&'static str] {
        match self {
            // A `GeoProperty` reserves exactly what a Property reserves.
            // Clause 4.7.3 closes with "an NGSI-LD GeoProperty which includes
            // additional Properties or Relationships shall be treated in the
            // same manner as an ordinary NGSI-LD Property", which is also why
            // both families read their value out of the same `value` member in
            // `AttributeType::value_key`. Table 5.2.7-1 does not restate the
            // `unitCode` of clause 4.5.2.2; clause 4.7.3 is what carries it
            // over.
            Self::Property | Self::GeoProperty => reserved_compact_members![
                compact_properties::VALUE,
                compact_properties::VALUES,
                compact_properties::PREVIOUS_VALUE,
                compact_properties::UNIT_CODE,
                compact_properties::VALUE_TYPE,
            ],
            Self::Relationship => reserved_compact_members![
                compact_properties::OBJECT,
                compact_properties::OBJECTS,
                compact_properties::PREVIOUS_OBJECT,
                compact_properties::OBJECT_TYPE,
                compact_properties::ENTITY,
            ],
            Self::VocabProperty => reserved_compact_members![
                compact_properties::VOCAB,
                compact_properties::VOCABS,
                compact_properties::PREVIOUS_VOCAB,
                compact_properties::VALUE_TYPE,
            ],
            Self::LanguageProperty => reserved_compact_members![
                compact_properties::LANGUAGE_MAP,
                compact_properties::LANGUAGE_MAPS,
                compact_properties::PREVIOUS_LANGUAGE_MAP,
                compact_properties::VALUE_TYPE,
            ],
            Self::JsonProperty => reserved_compact_members![
                compact_properties::JSON,
                compact_properties::JSONS,
                compact_properties::PREVIOUS_JSON,
                compact_properties::VALUE_TYPE,
            ],
            // The plural member is this family's own, `valueLists`, not the
            // generalized `values`: clause 4.5.21.2 prohibits the generalization
            // outright, and clause 4.5.9 gives the family `valueLists`.
            //
            // `unitCode` is inherited. Clause 4.5.21.2 makes a normalized
            // ListProperty "the same as the JSON-LD object in NGSI-LD Property
            // Representation defined in clause 4.5.2.2, with the following
            // differences", and the differences replace `value` with
            // `valueList` without touching the `unitCode` clause 4.5.2.2 lists
            // as Optional (unlike the four unitless families, whose own
            // clauses each name `unitCode` under Prohibited). Table 5.2.36-1
            // does not restate it; clause 4.5.21.2 is what carries it over.
            Self::ListProperty => reserved_compact_members![
                compact_properties::VALUE_LIST,
                compact_properties::VALUE_LISTS,
                compact_properties::PREVIOUS_VALUE_LIST,
                compact_properties::UNIT_CODE,
                compact_properties::VALUE_TYPE,
            ],
            Self::ListRelationship => reserved_compact_members![
                compact_properties::OBJECT_LIST,
                compact_properties::OBJECT_LISTS,
                compact_properties::PREVIOUS_OBJECT_LIST,
                compact_properties::OBJECT_TYPE,
                compact_properties::ENTITY_LIST,
            ],
        }
    }

    /// Whether the family defines the compact member `member`, one of its
    /// [`AttributeType::reserved_fields`]: the clause that defines the family
    /// lists it, and a member of that name on an instance of the family is the
    /// family's own rather than a sub-attribute.
    #[must_use]
    pub fn defines_member(self, member: &str) -> bool {
        self.reserved_fields().contains(&member)
    }

    /// Whether the compact member `member` is one an attribute instance's
    /// node carries for itself rather than a sub-attribute, whatever family it
    /// names by `type`: `type`, a member some family defines
    /// ([`AttributeType::defines_member`]), or `lang`, the non-reified
    /// sub-Property the core `@context` defines beside them.
    ///
    /// Clause 4.5.1 bars the terms the core `@context` defines as non-reified
    /// Properties as Attribute names, and each of these is one of them, so none
    /// names a sub-attribute of any node. A term the core `@context` does not
    /// define, such as `name`, is a sub-attribute name like any other.
    #[must_use]
    pub fn is_own_member(member: &str) -> bool {
        member == keyword::TYPE_ALIAS
            || NON_REIFIED_SUB_PROPERTIES.contains(&member)
            || AttributeType::ALL.into_iter().any(|family| family.defines_member(member))
    }

    /// Returns the short (compacted) name for this attribute type as a static string.
    ///
    /// Equivalent to `Display` / `IntoStaticStr` output (e.g. `"Property"`).
    #[must_use]
    pub fn short_name(self) -> &'static str {
        self.into()
    }

    /// Try to parse an expanded IRI string into an `AttributeType`.
    #[must_use]
    pub fn from_expanded_iri(iri: &str) -> Option<AttributeType> {
        Self::ALL.iter().find(|v| v.iri().as_str() == iri).copied()
    }

    /// All eight NGSI-LD attribute type variants.
    pub const ALL: [AttributeType; 8] = [
        Self::Property,
        Self::Relationship,
        Self::GeoProperty,
        Self::VocabProperty,
        Self::LanguageProperty,
        Self::JsonProperty,
        Self::ListProperty,
        Self::ListRelationship,
    ];
}

#[cfg(test)]
mod tests {
    use crate::attribute_type::{AttributeType, NON_REIFIED_SUB_PROPERTIES, SimplifiedValueEncoding};
    use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, core_context::NGSI_LD_CORE_CONTEXT_V19};
    use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};
    use std::str::FromStr;

    /// The families in declaration order, each with the literal the next
    /// tables name it by.
    const FAMILIES: [(AttributeType, &str); 8] = [
        (AttributeType::Property, "Property"),
        (AttributeType::Relationship, "Relationship"),
        (AttributeType::GeoProperty, "GeoProperty"),
        (AttributeType::VocabProperty, "VocabProperty"),
        (AttributeType::LanguageProperty, "LanguageProperty"),
        (AttributeType::JsonProperty, "JsonProperty"),
        (AttributeType::ListProperty, "ListProperty"),
        (AttributeType::ListRelationship, "ListRelationship"),
    ];

    #[test]
    fn every_attribute_type_is_spelled_as_its_ngsi_ld_type_token() {
        for (variant, token) in FAMILIES {
            pretty_assertions::assert_eq!(variant.to_string(), token);
            pretty_assertions::assert_eq!(variant.short_name(), token);
            pretty_assertions::assert_eq!(AsRef::<str>::as_ref(&variant), token);
            pretty_assertions::assert_eq!(AttributeType::from_str(token), Ok(variant), "{token}");
            let json = format!("\"{token}\"");
            pretty_assertions::assert_eq!(sonic_rs::to_string(&variant).expect("serialises"), json);
            pretty_assertions::assert_eq!(sonic_rs::from_str::<AttributeType>(&json).expect("deserialises"), variant);
        }
        pretty_assertions::assert_eq!(AttributeType::from_str("property"), Err(strum::ParseError::VariantNotFound));
    }

    /// Annex B maps each type token to `ngsi-ld:<token>`.
    #[test]
    fn every_attribute_type_expands_to_its_ngsi_ld_class_iri() {
        for (variant, token) in FAMILIES {
            let iri = format!("https://uri.etsi.org/ngsi-ld/{token}");
            pretty_assertions::assert_eq!(variant.iri_str(), iri);
            pretty_assertions::assert_eq!(AttributeType::from_expanded_iri(&iri), Some(variant), "{iri}");
        }
        pretty_assertions::assert_eq!(AttributeType::from_expanded_iri("https://example.com/Property"), None);
    }

    #[test]
    fn the_expanded_value_member_of_every_family_is_its_core_context_iri() {
        for (variant, id) in [
            (AttributeType::Property, "hasValue"),
            (AttributeType::Relationship, "hasObject"),
            (AttributeType::GeoProperty, "hasValue"),
            (AttributeType::VocabProperty, "hasVocab"),
            (AttributeType::LanguageProperty, "hasLanguageMap"),
            (AttributeType::JsonProperty, "hasJSON"),
            (AttributeType::ListProperty, "hasValueList"),
            (AttributeType::ListRelationship, "hasObjectList"),
        ] {
            let iri = format!("https://uri.etsi.org/ngsi-ld/{id}");
            pretty_assertions::assert_eq!(variant.value_key_str(), iri, "{variant}");
            pretty_assertions::assert_eq!(variant.value_key().as_str(), iri, "{variant}");
        }
    }

    #[test]
    fn the_compacted_value_member_of_every_family_is_its_core_context_term() {
        for (variant, term) in [
            (AttributeType::Property, "value"),
            (AttributeType::Relationship, "object"),
            (AttributeType::GeoProperty, "value"),
            (AttributeType::VocabProperty, "vocab"),
            (AttributeType::LanguageProperty, "languageMap"),
            (AttributeType::JsonProperty, "json"),
            (AttributeType::ListProperty, "valueList"),
            (AttributeType::ListRelationship, "objectList"),
        ] {
            pretty_assertions::assert_eq!(variant.compact_value_key(), term, "{variant}");
        }
    }

    /// Annex B maps `jsons` to `ngsi-ld:jsons`, the one simplified temporal
    /// member with no `has` form.
    #[test]
    fn the_expanded_simplified_temporal_member_of_every_family_is_its_core_context_iri() {
        for (variant, id) in [
            (AttributeType::Property, "hasValues"),
            (AttributeType::Relationship, "hasObjects"),
            (AttributeType::GeoProperty, "hasValues"),
            (AttributeType::VocabProperty, "hasVocabs"),
            (AttributeType::LanguageProperty, "hasLanguageMaps"),
            (AttributeType::JsonProperty, "jsons"),
            (AttributeType::ListProperty, "hasValueLists"),
            (AttributeType::ListRelationship, "hasObjectLists"),
        ] {
            let iri = format!("https://uri.etsi.org/ngsi-ld/{id}");
            pretty_assertions::assert_eq!(variant.expanded_temporal_values_key_str(), iri, "{variant}");
            pretty_assertions::assert_eq!(variant.expanded_temporal_values_key().as_str(), iri, "{variant}");
        }
    }

    #[test]
    fn the_previous_value_member_of_every_family_is_its_core_context_term() {
        for (variant, term) in [
            (AttributeType::Property, "previousValue"),
            (AttributeType::Relationship, "previousObject"),
            (AttributeType::GeoProperty, "previousValue"),
            (AttributeType::VocabProperty, "previousVocab"),
            (AttributeType::LanguageProperty, "previousLanguageMap"),
            (AttributeType::JsonProperty, "previousJson"),
            (AttributeType::ListProperty, "previousValueList"),
            (AttributeType::ListRelationship, "previousObjectList"),
        ] {
            pretty_assertions::assert_eq!(variant.previous_key(), term, "{variant}");
        }
    }

    /// Clause 4.5.9 names the member each family collapses into, and names
    /// `valueLists` / `objectLists` for the two list families rather than the
    /// `values` / `objects` they specialize.
    #[test]
    fn every_family_collapses_into_the_simplified_temporal_member_clause_4_5_9_names_it() {
        for (variant, member) in [
            (AttributeType::Property, "values"),
            (AttributeType::GeoProperty, "values"),
            (AttributeType::Relationship, "objects"),
            (AttributeType::LanguageProperty, "languageMaps"),
            (AttributeType::JsonProperty, "jsons"),
            (AttributeType::VocabProperty, "vocabs"),
            (AttributeType::ListProperty, "valueLists"),
            (AttributeType::ListRelationship, "objectLists"),
        ] {
            pretty_assertions::assert_eq!(variant.temporal_values_key(), member, "{variant}");
        }
    }

    /// Clauses 4.5.4 and 4.5.9 wrap a `languageMap`, a `json` and a `vocab`
    /// in a one-member object and leave every other family's value bare.
    #[test]
    fn only_the_three_wrapped_families_name_their_simplified_value() {
        let wrapped = [AttributeType::LanguageProperty, AttributeType::JsonProperty, AttributeType::VocabProperty];
        for variant in AttributeType::ALL {
            let expected = if wrapped.contains(&variant) {
                SimplifiedValueEncoding::Wrapped
            } else {
                SimplifiedValueEncoding::Bare
            };
            pretty_assertions::assert_eq!(variant.simplified_value_encoding(), expected, "{variant}");
        }
    }

    /// Only the Relationship families define `objectType` and the inline
    /// target members; every other family defines `valueType` (clauses 4.5.2,
    /// 4.5.3, 4.5.18, 4.5.20, 4.5.21, 4.5.22, 4.5.24).
    #[test]
    fn the_relationship_families_alone_define_the_object_members() {
        for variant in AttributeType::ALL {
            let relationship = matches!(variant, AttributeType::Relationship | AttributeType::ListRelationship);
            pretty_assertions::assert_eq!(variant.defines_member(compact_properties::OBJECT_TYPE), relationship, "{variant}");
            pretty_assertions::assert_eq!(variant.defines_member(compact_properties::VALUE_TYPE), !relationship, "{variant}");
        }
        assert!(AttributeType::Relationship.defines_member(compact_properties::ENTITY));
        assert!(AttributeType::ListRelationship.defines_member(compact_properties::ENTITY_LIST));
        assert!(!AttributeType::Property.defines_member("speed"));
    }

    /// Clause 4.5.1 bars the core `@context`'s non-reified terms as Attribute
    /// names, which is what makes a family's members its own: every member a
    /// family defines is a term of the v1.9 core `@context`.
    #[test]
    fn every_member_a_family_defines_is_a_core_context_term() {
        let context: Value = sonic_rs::from_str(NGSI_LD_CORE_CONTEXT_V19).expect("the core context is JSON");
        let terms = context.get("@context").and_then(Value::as_object).expect("a context object");
        for variant in AttributeType::ALL {
            for member in variant.reserved_fields() {
                assert!(terms.contains_key(member), "{variant} defines {member}, which the core context does not");
            }
        }
        for member in NON_REIFIED_SUB_PROPERTIES {
            assert!(terms.contains_key(&member), "{member} is no core context term");
        }
    }

    /// A node may name any family by `type`, so `type`, every family's
    /// members and `lang` are its own; `name` and `entityIdSealed`, which the
    /// core `@context` does not define, and any other name are sub-attribute
    /// names.
    #[test]
    fn the_type_member_and_every_familys_members_are_a_nodes_own_and_other_names_are_not() {
        for member in [
            "type",
            "value",
            "object",
            "languageMap",
            "vocab",
            "json",
            "valueList",
            "objectList",
            "entity",
            "entityList",
            "previousValue",
            "unitCode",
            "valueType",
            "objectType",
            "observedAt",
            "datasetId",
            "instanceId",
            "deletedAt",
            "lang",
        ] {
            assert!(AttributeType::is_own_member(member), "{member}");
        }
        for member in [
            "name",
            "speed",
            "entityIdSealed",
            "https://uri.etsi.org/ngsi-ld/hasValue",
            "https://uri.etsi.org/ngsi-ld/unitCode",
        ] {
            assert!(!AttributeType::is_own_member(member), "{member}");
        }
    }

    #[test]
    fn every_family_reserves_the_seven_instance_members_of_the_core_context() {
        for variant in AttributeType::ALL {
            for member in ["observedAt", "expiresAt", "datasetId", "instanceId", "createdAt", "modifiedAt", "deletedAt"] {
                assert!(variant.reserved_fields().contains(&member), "{variant} reserves {member}");
            }
        }
    }

    /// Clauses 4.5.3.2, 4.5.18.2, 4.5.20.2, 4.5.22.2 and 4.5.24.2 say a unit
    /// code "shall never be present" on the other five families.
    #[test]
    fn the_unit_code_is_reserved_only_by_the_quantity_bearing_families() {
        for variant in AttributeType::ALL {
            let quantity = matches!(variant, AttributeType::Property | AttributeType::GeoProperty | AttributeType::ListProperty);
            pretty_assertions::assert_eq!(variant.defines_member("unitCode"), quantity, "{variant}");
        }
    }

    /// The match has no wildcard, so a ninth family fails to compile here and
    /// cannot be left out of the list.
    #[test]
    fn the_list_of_all_attribute_types_holds_every_variant_once() {
        const fn position(family: AttributeType) -> usize {
            match family {
                AttributeType::Property => 0,
                AttributeType::Relationship => 1,
                AttributeType::GeoProperty => 2,
                AttributeType::VocabProperty => 3,
                AttributeType::LanguageProperty => 4,
                AttributeType::JsonProperty => 5,
                AttributeType::ListProperty => 6,
                AttributeType::ListRelationship => 7,
            }
        }
        pretty_assertions::assert_eq!(AttributeType::ALL.map(position), [0, 1, 2, 3, 4, 5, 6, 7]);
    }
}
