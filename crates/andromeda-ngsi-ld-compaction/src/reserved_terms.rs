//! The expanded names NGSI-LD reserves, as the terms compaction asks about.
//!
//! The walk selects a key for each reserved member of an instance, its value
//! carrier, `observedAt`, `datasetId` and the rest (clause 4.5), and for each
//! family it writes as an `@type`. The terms are built once for the process.

use andromeda_ngsi_ld_entity::document::value_carrier::ValueCarrier;
use andromeda_ngsi_ld_geometry::geometry_type::GeometryType;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_vocabulary::expanded::{classes, properties};
use iri_rs::Iri;
use jsonld::{BlankIdBuf, Id, IriBuf, Term};
use std::{array, sync::LazyLock};
use strum::{EnumCount, VariantArray};

/// A term for an expanded IRI.
pub(crate) type IriTerm = Term<IriBuf, BlankIdBuf>;

/// The reserved terms, built on first use.
static RESERVED: LazyLock<ReservedTerms> = LazyLock::new(ReservedTerms::new);

/// The reserved terms.
pub(crate) fn reserved() -> &'static ReservedTerms {
    &RESERVED
}

/// A member NGSI-LD reserves in an entity or an attribute instance, which
/// the walk writes under the key its expanded name selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumCount, VariantArray)]
pub(crate) enum ReservedMember {
    /// `hasValue`.
    Value,
    /// `hasObject`.
    Object,
    /// `hasLanguageMap`.
    LanguageMap,
    /// `hasVocab`.
    Vocab,
    /// `hasJSON`.
    Json,
    /// `hasValueList`.
    ValueList,
    /// `hasObjectList`.
    ObjectList,
    /// `scope` (clause 4.18).
    Scope,
    /// `expiresAt` (clause 4.22).
    ExpiresAt,
    /// `observedAt`.
    ObservedAt,
    /// `createdAt` (clause 4.8).
    CreatedAt,
    /// `modifiedAt` (clause 4.8).
    ModifiedAt,
    /// `deletedAt` (clause 4.8).
    DeletedAt,
    /// `datasetId` (clause 4.5.5).
    DatasetId,
    /// `instanceId` (clause 4.5.7).
    InstanceId,
    /// `unitCode`.
    UnitCode,
    /// `valueType`.
    ValueType,
    /// `objectType`.
    ObjectType,
    /// `entityIdSealed` (clause 4.5.2.2).
    EntityIdSealed,
    /// `entityTypeSealed` (clause 4.5.2.2).
    EntityTypeSealed,
    /// The `GeoJSON` `coordinates` member.
    Coordinates,
    /// The `GeoJSON` `bbox` member (IETF RFC 7946 section 5).
    Bbox,
}

impl ReservedMember {
    /// The member a value carrier is written under.
    pub(crate) const fn carrier(carrier: ValueCarrier) -> ReservedMember {
        match carrier {
            ValueCarrier::Value => ReservedMember::Value,
            ValueCarrier::Object => ReservedMember::Object,
            ValueCarrier::LanguageMap => ReservedMember::LanguageMap,
            ValueCarrier::Vocab => ReservedMember::Vocab,
            ValueCarrier::Json => ReservedMember::Json,
            ValueCarrier::ValueList => ReservedMember::ValueList,
            ValueCarrier::ObjectList => ReservedMember::ObjectList,
        }
    }

    /// The position of the member in a table of every reserved member: its
    /// place in [`ReservedMember::VARIANTS`].
    pub(crate) const fn slot(self) -> usize {
        self as usize
    }

    /// The expanded name of the member.
    const fn iri(self) -> Iri<&'static str> {
        match self {
            ReservedMember::Value => ValueCarrier::Value.iri(),
            ReservedMember::Object => ValueCarrier::Object.iri(),
            ReservedMember::LanguageMap => ValueCarrier::LanguageMap.iri(),
            ReservedMember::Vocab => ValueCarrier::Vocab.iri(),
            ReservedMember::Json => ValueCarrier::Json.iri(),
            ReservedMember::ValueList => ValueCarrier::ValueList.iri(),
            ReservedMember::ObjectList => ValueCarrier::ObjectList.iri(),
            ReservedMember::Scope => properties::SCOPE,
            ReservedMember::ExpiresAt => properties::EXPIRES_AT,
            ReservedMember::ObservedAt => properties::OBSERVED_AT,
            ReservedMember::CreatedAt => properties::CREATED_AT,
            ReservedMember::ModifiedAt => properties::MODIFIED_AT,
            ReservedMember::DeletedAt => properties::DELETED_AT,
            ReservedMember::DatasetId => properties::DATASET_ID,
            ReservedMember::InstanceId => properties::INSTANCE_ID,
            ReservedMember::UnitCode => properties::UNIT_CODE,
            ReservedMember::ValueType => properties::VALUE_TYPE,
            ReservedMember::ObjectType => properties::OBJECT_TYPE,
            ReservedMember::EntityIdSealed => properties::ENTITY_ID_SEALED,
            ReservedMember::EntityTypeSealed => properties::ENTITY_TYPE_SEALED,
            ReservedMember::Coordinates => properties::COORDINATES,
            ReservedMember::Bbox => properties::BBOX,
        }
    }
}

/// The position of a family in a table of every family.
pub(crate) const fn family_slot(family: AttributeType) -> usize {
    match family {
        AttributeType::Property => 0,
        AttributeType::Relationship => 1,
        AttributeType::GeoProperty => 2,
        AttributeType::LanguageProperty => 3,
        AttributeType::VocabProperty => 4,
        AttributeType::JsonProperty => 5,
        AttributeType::ListProperty => 6,
        AttributeType::ListRelationship => 7,
    }
}

/// The position of a geometry type in a table of every geometry type.
pub(crate) const fn geometry_type_slot(geometry_type: GeometryType) -> usize {
    match geometry_type {
        GeometryType::Point => 0,
        GeometryType::MultiPoint => 1,
        GeometryType::LineString => 2,
        GeometryType::MultiLineString => 3,
        GeometryType::Polygon => 4,
        GeometryType::MultiPolygon => 5,
    }
}

/// How many families there are.
pub(crate) const FAMILY_COUNT: usize = FAMILIES.len();

/// How many `GeoJSON` geometry types there are.
pub(crate) const GEOMETRY_TYPE_COUNT: usize = GEOMETRY_TYPES.len();

/// The expanded names the walk writes reserved members under.
#[derive(Debug)]
pub(crate) struct ReservedTerms {
    /// `ngsi-ld:DateTime`, the datatype of every clause 4.8 and 4.22 time.
    pub(crate) date_time: IriBuf,
    /// The reserved members, each at its [`ReservedMember::slot`].
    members: [IriTerm; ReservedMember::COUNT],
    /// The family types, each at its [`family_slot`].
    families: [IriTerm; FAMILY_COUNT],
    /// The `GeoJSON` geometry types, each at its [`geometry_type_slot`].
    geometry_types: [IriTerm; GEOMETRY_TYPE_COUNT],
}

impl ReservedTerms {
    /// Build every reserved term.
    fn new() -> ReservedTerms {
        ReservedTerms {
            date_time: IriBuf::from(classes::DATE_TIME),
            members: array::from_fn(|slot| term(ReservedMember::VARIANTS[slot].iri())),
            families: FAMILIES.map(|family| term(family.iri())),
            geometry_types: GEOMETRY_TYPES.map(|(_, iri)| term(iri)),
        }
    }

    /// The term of a reserved member.
    pub(crate) const fn member(&self, member: ReservedMember) -> &IriTerm {
        &self.members[member.slot()]
    }

    /// The `@type` term of a geometry node of `geometry_type`.
    pub(crate) const fn geometry_type(&self, geometry_type: GeometryType) -> &IriTerm {
        &self.geometry_types[geometry_type_slot(geometry_type)]
    }

    /// The `@type` term of `family`.
    pub(crate) const fn family(&self, family: AttributeType) -> &IriTerm {
        &self.families[family_slot(family)]
    }
}

/// Every attribute family, each at its [`family_slot`].
const FAMILIES: [AttributeType; 8] = [
    AttributeType::Property,
    AttributeType::Relationship,
    AttributeType::GeoProperty,
    AttributeType::LanguageProperty,
    AttributeType::VocabProperty,
    AttributeType::JsonProperty,
    AttributeType::ListProperty,
    AttributeType::ListRelationship,
];

/// Every `GeoJSON` geometry type and its expanded name, each at its
/// [`geometry_type_slot`].
const GEOMETRY_TYPES: [(GeometryType, Iri<&'static str>); 6] = [
    (GeometryType::Point, classes::POINT),
    (GeometryType::MultiPoint, classes::MULTI_POINT),
    (GeometryType::LineString, classes::LINE_STRING),
    (GeometryType::MultiLineString, classes::MULTI_LINE_STRING),
    (GeometryType::Polygon, classes::POLYGON),
    (GeometryType::MultiPolygon, classes::MULTI_POLYGON),
];

/// The term for a vocabulary IRI.
fn term(iri: Iri<&'static str>) -> IriTerm {
    Term::Id(Id::iri(IriBuf::from(iri)))
}

#[cfg(test)]
mod tests {
    use crate::reserved_terms::{FAMILIES, GEOMETRY_TYPES, ReservedMember, family_slot, geometry_type_slot, reserved};
    use andromeda_ngsi_ld_entity::document::value_carrier::ValueCarrier;
    use strum::VariantArray;

    #[test]
    fn every_member_family_and_geometry_type_finds_its_own_term() {
        for (slot, member) in ReservedMember::VARIANTS.iter().copied().enumerate() {
            pretty_assertions::assert_eq!(member.slot(), slot);
            pretty_assertions::assert_eq!(reserved().member(member).as_str(), member.iri().as_str());
        }
        for (slot, family) in FAMILIES.into_iter().enumerate() {
            pretty_assertions::assert_eq!(family_slot(family), slot);
            pretty_assertions::assert_eq!(reserved().family(family).as_str(), family.iri().as_str());
        }
        for (slot, (geometry_type, iri)) in GEOMETRY_TYPES.into_iter().enumerate() {
            pretty_assertions::assert_eq!(geometry_type_slot(geometry_type), slot);
            pretty_assertions::assert_eq!(reserved().geometry_type(geometry_type).as_str(), iri.as_str());
        }
    }

    #[test]
    fn every_carrier_is_the_member_of_its_own_name() {
        for carrier in [
            ValueCarrier::Value,
            ValueCarrier::Object,
            ValueCarrier::LanguageMap,
            ValueCarrier::Vocab,
            ValueCarrier::Json,
            ValueCarrier::ValueList,
            ValueCarrier::ObjectList,
        ] {
            pretty_assertions::assert_eq!(reserved().member(ReservedMember::carrier(carrier)).as_str(), carrier.iri().as_str());
        }
    }
}
