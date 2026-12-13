//! The family of an attribute instance and the value that family carries
//! (clause 4.5).
//!
//! Exactly one family per instance. Each variant holds the members only that
//! family defines, so a `unitCode` on a Relationship or an `objectType` on a
//! Property is not a state this type can reach (clauses 4.5.2.2, 4.5.3.2,
//! 4.5.18.2, 4.5.20.2, 4.5.21.2, 4.5.22.2, 4.5.24.2). The `ngsildproof`
//! Property is a variant of its own, because it alone carries the two seals
//! and its value is a typed proof (clause 4.5.2.2): a seal on any other
//! Property, or a proof that is not one, is not a state either.

use crate::{
    expanded_value::ExpandedValue,
    geometry_value::GeometryValue,
    language_entries::LanguageEntries,
    list_object::ListObject,
    non_empty::NonEmpty,
    proof::{attribute_proof::AttributeProof, proof_fault::ProofFault, proof_seals::ProofSeals},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, reference::NgsiLdReference, uri::Uri};
use cefact_units::UnitCode;

/// One instance's family and value.
#[derive(Clone, Debug, PartialEq)]
pub enum FamilyValue {
    /// A Property (clause 4.5.2): `hasValue` may hold several values.
    Property {
        /// The values of `hasValue`, in order; none is the empty array, an
        /// NGSI-LD Value like any other array (clause 3.1, Table 5.2.5-1).
        values: Vec<ExpandedValue>,
        /// The `unitCode`.
        unit_code: Option<UnitCode>,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// The `ngsildproof` Property of a sealed attribute (clause 4.5.2.2):
    /// its seals and the W3C Data Integrity proof its value is.
    Proof(Box<AttributeProof>),
    /// A `GeoProperty` (clause 4.7).
    GeoProperty {
        /// The geometry of `hasValue`.
        geometry: GeometryValue,
        /// The `unitCode` clause 4.7.3 carries over from the Property.
        unit_code: Option<UnitCode>,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// A Relationship (clause 4.5.3), its targets in order.
    Relationship {
        /// The targets of `hasObject`.
        objects: NonEmpty<Uri>,
        /// The `objectType` entries.
        object_types: Vec<NgsiLdReference>,
    },
    /// A `LanguageProperty` (clause 4.5.18).
    LanguageProperty {
        /// The entries of `hasLanguageMap`.
        entries: LanguageEntries,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// A `VocabProperty` (clause 4.5.20).
    VocabProperty {
        /// The terms of `hasVocab`.
        vocab: NonEmpty<NgsiLdReference>,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// A `JsonProperty` (clause 4.5.24).
    JsonProperty {
        /// The literals of `hasJSON`.
        json: NonEmpty<JsonLiteral>,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// A `ListProperty` (clause 4.5.21).
    ListProperty {
        /// The items of `hasValueList`, in order.
        items: Vec<ExpandedValue>,
        /// The `unitCode` clause 4.5.21.2 inherits from the Property.
        unit_code: Option<UnitCode>,
        /// The `valueType`.
        value_type: Option<NgsiLdReference>,
    },
    /// A `ListRelationship` (clause 4.5.22).
    ListRelationship {
        /// The targets of `hasObjectList`, in order, each in its stored
        /// spelling.
        objects: Vec<ListObject>,
        /// The `objectType` entries.
        object_types: Vec<NgsiLdReference>,
    },
}

impl FamilyValue {
    /// The `ngsildproof` this Property value is once sealed with `seals`
    /// (clause 4.5.2.2): its one value read as the proof, its `unitCode` and
    /// `valueType` kept.
    ///
    /// # Errors
    ///
    /// Returns [`ProofFault::NotAProperty`] for a value of another family, and
    /// the fault of a value that is no proof.
    pub fn sealed(self, seals: ProofSeals) -> Result<FamilyValue, ProofFault> {
        match self {
            FamilyValue::Property { values, unit_code, value_type } => {
                let mut proof = AttributeProof::try_from_values(seals, values)?;
                proof.set_unit_code(unit_code);
                proof.set_value_type(value_type);
                Ok(FamilyValue::Proof(Box::new(proof)))
            }
            FamilyValue::Proof(mut proof) => {
                proof.set_seals(seals);
                Ok(FamilyValue::Proof(proof))
            }
            other @ (FamilyValue::GeoProperty { .. }
            | FamilyValue::Relationship { .. }
            | FamilyValue::LanguageProperty { .. }
            | FamilyValue::VocabProperty { .. }
            | FamilyValue::JsonProperty { .. }
            | FamilyValue::ListProperty { .. }
            | FamilyValue::ListRelationship { .. }) => Err(ProofFault::NotAProperty(other.family())),
        }
    }

    /// The seal, for the `ngsildproof` Property.
    #[must_use]
    pub fn proof(&self) -> Option<&AttributeProof> {
        match self {
            FamilyValue::Proof(proof) => Some(proof),
            FamilyValue::Property { .. }
            | FamilyValue::GeoProperty { .. }
            | FamilyValue::Relationship { .. }
            | FamilyValue::LanguageProperty { .. }
            | FamilyValue::VocabProperty { .. }
            | FamilyValue::JsonProperty { .. }
            | FamilyValue::ListProperty { .. }
            | FamilyValue::ListRelationship { .. } => None,
        }
    }

    /// The family.
    #[must_use]
    pub const fn family(&self) -> AttributeType {
        match self {
            FamilyValue::Property { .. } | FamilyValue::Proof(_) => AttributeType::Property,
            FamilyValue::GeoProperty { .. } => AttributeType::GeoProperty,
            FamilyValue::Relationship { .. } => AttributeType::Relationship,
            FamilyValue::LanguageProperty { .. } => AttributeType::LanguageProperty,
            FamilyValue::VocabProperty { .. } => AttributeType::VocabProperty,
            FamilyValue::JsonProperty { .. } => AttributeType::JsonProperty,
            FamilyValue::ListProperty { .. } => AttributeType::ListProperty,
            FamilyValue::ListRelationship { .. } => AttributeType::ListRelationship,
        }
    }

    /// The `unitCode`, for the families that define one.
    #[must_use]
    pub const fn unit_code(&self) -> Option<UnitCode> {
        match self {
            FamilyValue::Property { unit_code, .. } | FamilyValue::GeoProperty { unit_code, .. } | FamilyValue::ListProperty { unit_code, .. } => *unit_code,
            FamilyValue::Proof(proof) => proof.unit_code(),
            FamilyValue::Relationship { .. }
            | FamilyValue::LanguageProperty { .. }
            | FamilyValue::VocabProperty { .. }
            | FamilyValue::JsonProperty { .. }
            | FamilyValue::ListRelationship { .. } => None,
        }
    }

    /// The `valueType`, for the families that define one.
    #[must_use]
    pub const fn value_type(&self) -> Option<&NgsiLdReference> {
        match self {
            FamilyValue::Property { value_type, .. }
            | FamilyValue::GeoProperty { value_type, .. }
            | FamilyValue::LanguageProperty { value_type, .. }
            | FamilyValue::VocabProperty { value_type, .. }
            | FamilyValue::JsonProperty { value_type, .. }
            | FamilyValue::ListProperty { value_type, .. } => value_type.as_ref(),
            FamilyValue::Proof(proof) => proof.value_type(),
            FamilyValue::Relationship { .. } | FamilyValue::ListRelationship { .. } => None,
        }
    }

    /// The `objectType` entries, for the two relationship families.
    #[must_use]
    pub fn object_types(&self) -> &[NgsiLdReference] {
        match self {
            FamilyValue::Relationship { object_types, .. } | FamilyValue::ListRelationship { object_types, .. } => object_types,
            FamilyValue::Property { .. }
            | FamilyValue::Proof(_)
            | FamilyValue::GeoProperty { .. }
            | FamilyValue::LanguageProperty { .. }
            | FamilyValue::VocabProperty { .. }
            | FamilyValue::JsonProperty { .. }
            | FamilyValue::ListProperty { .. } => &[],
        }
    }

    /// The geometry, for a `GeoProperty`.
    #[must_use]
    pub const fn geometry(&self) -> Option<&GeometryValue> {
        match self {
            FamilyValue::GeoProperty { geometry, .. } => Some(geometry),
            FamilyValue::Property { .. }
            | FamilyValue::Proof(_)
            | FamilyValue::Relationship { .. }
            | FamilyValue::LanguageProperty { .. }
            | FamilyValue::VocabProperty { .. }
            | FamilyValue::JsonProperty { .. }
            | FamilyValue::ListProperty { .. }
            | FamilyValue::ListRelationship { .. } => None,
        }
    }
}
