//! A resource read from the compact node of a request body.
//!
//! A body is read through the terms of the context it was written under, as
//! every compact document written under a context is: the containers of its
//! terms are undone first, and the aliases of core terms are read after
//! (clause 5.5.7).

use crate::{bounded_read_failure::BoundedReadFailure, request_body::DecodeBounds};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, bounded_piece::BoundedPiece, context_reading::ContextReading},
    payload_budget::PayloadBudgetExceeded,
    value_budget::ValueBudget,
};

/// A resource a request body is read into from a compact node.
pub(crate) trait NodeRead: Sized {
    /// Read the resource from `node`, the body as a Context Producer wrote it.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for a node the resource cannot be read
    /// from.
    fn read_node<'n, N: CompactNode<'n>>(node: N) -> Result<Self, sonic_rs::Error>;
}

/// Read a `T` from `piece`, the one JSON value of a request body, in place,
/// through `reading`.
///
/// # Errors
///
/// Returns the failure of [`NodeRead::read_node`].
pub(crate) fn read_request_node<T: NodeRead>(piece: JsonPiece<'_>, reading: ContextReading<'_>) -> Result<T, sonic_rs::Error> {
    T::read_node(reading.read(piece))
}

/// Read a `T` as [`read_request_node`] does, each geometry and each growing
/// member of the body recorded within `bounds` (clause 6.3.2).
///
/// # Errors
///
/// Returns [`BoundedReadFailure::Unreadable`] as [`read_request_node`]
/// fails, and [`BoundedReadFailure::OverBudget`] for a body whose reading
/// spent the entity's value budget, which the count of the entity refuses.
pub(crate) fn read_bounded_request_node<T: NodeRead>(piece: JsonPiece<'_>, reading: ContextReading<'_>, bounds: DecodeBounds) -> Result<T, BoundedReadFailure> {
    let values = ValueBudget::new(bounds.entity_values());
    let read = T::read_node(reading.read(BoundedPiece::new(piece, bounds.geometry_positions(), &values)))?;
    if values.is_exceeded() {
        return Err(BoundedReadFailure::OverBudget(PayloadBudgetExceeded::EntityJsonValues {
            limit: bounds.entity_values(),
        }));
    }
    Ok(read)
}
