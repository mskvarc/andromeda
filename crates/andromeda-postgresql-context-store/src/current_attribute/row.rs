//! One `current_attributes` row: a top-level attribute instance with its
//! sub-attribute tree, and the instance's own system times.

use andromeda_postgresql_attribute_instance::{stored_members::InstanceMembers, sub_attribute::SubAttributeElement};
use andromeda_postgresql_encoding::array_literal::IntegerArrayLiteral;
use chrono::{DateTime, Utc};

/// One row of `current_attributes`, for one Entity, its instance's own system
/// times held as `T`, its place among the Entity's rows as `O` and its
/// sub-attribute tree as `S`.
///
/// A row a write stages holds [`RowSystemTimes`], since a committed instance
/// is always stamped, and a [`WrittenTree`], whose equality keys were derived
/// from the values flattened. A row a read returns holds an `Option` of the
/// times, `None` exactly when the read left them unread, and the elements
/// alone: a row read back carries no keys.
#[derive(Debug, PartialEq)]
pub struct CurrentAttributeRow<T, O = i32, S = Vec<SubAttributeElement>> {
    /// Where the instance stands among the Entity's attribute instances,
    /// attributes in order and each attribute's datasets in order. A row read
    /// back or flattened from a state holds its ordinal, which strictly
    /// increases along that order, gaps allowed; a row an update stages holds
    /// the placement the update states it at.
    pub ordinal: O,
    /// The instance's members.
    pub members: InstanceMembers,
    /// The instance's own `createdAt` and `modifiedAt` (clause 4.8). The
    /// times of its sub-attributes are their elements' own, read with the
    /// elements whatever `T` holds.
    pub system_times: T,
    /// The instance's sub-attributes in pre-order: every element before its
    /// children, siblings and dataset instances in written order.
    pub sub_attributes: S,
}

/// The sub-attribute tree a write stages for one row.
#[derive(Debug, PartialEq)]
pub struct WrittenTree {
    /// The elements in pre-order.
    pub elements: Vec<SubAttributeElement>,
    /// The clause 4.9 equality keys of the tree, as the array literal
    /// `sub_eq_keys` is staged in; `None` when no element holds a keyed
    /// value.
    pub keys: Option<IntegerArrayLiteral>,
}

/// The `createdAt` and `modifiedAt` (clause 4.8) of the instance one row
/// holds, which a row always holds or leaves out together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowSystemTimes {
    /// `created_at`.
    pub created_at: DateTime<Utc>,
    /// `modified_at`.
    pub modified_at: DateTime<Utc>,
}
