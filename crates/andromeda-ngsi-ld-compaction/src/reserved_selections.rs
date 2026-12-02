//! The answers term selection gives one request for what NGSI-LD reserves,
//! each remembered in a fixed cell.
//!
//! Every attribute instance of a page writes the same reserved members (its
//! value carrier, `observedAt`, `unitCode`, `datasetId`, `objectType` and the
//! rest) with the same few shapes of value, and the same family and geometry
//! types. Their answers are kept in cells indexed by member and shape class,
//! by family and by geometry type, so reading one is an atomic load and no
//! lookup. A reserved member written with any other shape is remembered by
//! its name with the names of the model.

use crate::{
    reserved_terms::{FAMILY_COUNT, GEOMETRY_TYPE_COUNT, ReservedMember, family_slot, geometry_type_slot},
    selection::{Selection, TypeValue},
    value_shape::ShapeClass,
};
use andromeda_ngsi_ld_geometry::geometry_type::GeometryType;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use std::{array, sync::OnceLock};
use strum::EnumCount;

/// The keys of one reserved member, by shape class.
type MemberCells = [OnceLock<Selection>; ShapeClass::COUNT];

/// The remembered answers for what NGSI-LD reserves.
///
/// Several kilobytes of cells, so it is held boxed: every future holding an
/// operation's compactor would otherwise carry them inline.
#[derive(Debug)]
pub(crate) struct ReservedSelections {
    /// The key of each reserved member for each shape class.
    member_keys: [MemberCells; ReservedMember::COUNT],
    /// What each family compacts to as an `@type` value.
    family_types: [OnceLock<TypeValue>; FAMILY_COUNT],
    /// What each `GeoJSON` geometry type compacts to as an `@type` value.
    geometry_types: [OnceLock<TypeValue>; GEOMETRY_TYPE_COUNT],
}

impl ReservedSelections {
    /// No answer remembered yet.
    pub(crate) fn boxed() -> Box<ReservedSelections> {
        Box::new(ReservedSelections {
            member_keys: array::from_fn(|_| array::from_fn(|_| OnceLock::new())),
            family_types: array::from_fn(|_| OnceLock::new()),
            geometry_types: array::from_fn(|_| OnceLock::new()),
        })
    }

    /// The key of `member` for a value of `class`, selected by `select` the
    /// first time.
    pub(crate) fn member_key(&self, member: ReservedMember, class: ShapeClass, select: impl FnOnce() -> Selection) -> Selection {
        self.member_keys[member.slot()][class.slot()].get_or_init(select).clone()
    }

    /// What `family` compacts to as an `@type` value, compacted by `compact`
    /// the first time.
    pub(crate) fn family_type(&self, family: AttributeType, compact: impl FnOnce() -> TypeValue) -> TypeValue {
        self.family_types[family_slot(family)].get_or_init(compact).clone()
    }

    /// What `geometry_type` compacts to as an `@type` value, compacted by
    /// `compact` the first time.
    pub(crate) fn geometry_type(&self, geometry_type: GeometryType, compact: impl FnOnce() -> TypeValue) -> TypeValue {
        self.geometry_types[geometry_type_slot(geometry_type)].get_or_init(compact).clone()
    }
}
