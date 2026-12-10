//! What a body decoded straight from its text is read through, at every
//! depth: the terms of its context, and the position limit a geometry of it
//! is recorded within.

use crate::compact_node::context_reading::ContextReading;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;

/// How an [`AliasedDeserializer`](crate::aliased_deserializer::AliasedDeserializer)
/// reads a body and every value nested in it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodyReading<'a> {
    /// The aliases and containers the body is read through.
    context: ContextReading<'a>,
    /// The positions a geometry of the body may hold, when a geometry that
    /// asks for it is recorded only that far.
    positions: Option<GeometryPositionLimit>,
}

impl<'a> BodyReading<'a> {
    /// A body read through `context`, its geometries recorded within
    /// `positions` when there is such a limit.
    pub(crate) const fn new(context: ContextReading<'a>, positions: Option<GeometryPositionLimit>) -> BodyReading<'a> {
        BodyReading { context, positions }
    }

    /// The aliases and containers the body is read through.
    pub(crate) const fn context(self) -> ContextReading<'a> {
        self.context
    }

    /// The positions a geometry of the body may hold, when there is a limit.
    pub(crate) const fn positions(self) -> Option<GeometryPositionLimit> {
        self.positions
    }

    /// The reading a typed member of the body is decoded through: the typed
    /// member reading of the same terms, within the same position limit.
    pub(crate) const fn for_typed_member(self) -> BodyReading<'a> {
        BodyReading {
            context: self.context.for_typed_member(),
            positions: self.positions,
        }
    }
}
