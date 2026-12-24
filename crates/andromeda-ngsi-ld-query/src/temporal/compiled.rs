//! The compiled, context-expanded form of a temporal query.

use crate::{
    entity_selection::EntitySelection,
    projection::expanded_projection::ExpandedProjection,
    temporal::{
        contributed_entities::ContributedEntities,
        instance_selection::InstanceSelection,
        ordering::TemporalEntityOrdering,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use typed_builder::TypedBuilder;

/// Compiled temporal query ready to be lowered to a store query.
///
/// Produced by expanding and validating `TemporalQueryParameters` against the
/// active JSON-LD context.
///
/// The parts are separated because they change for unrelated reasons and are
/// read by unrelated code: stage 1 of the statement reads only
/// [`EntitySelection`] and [`TemporalWindow`], stage 2 reads only
/// [`InstanceSelection`] and the window, and the renderers read only
/// [`Representation`]. Holding them as one flat record let each of those reach
/// whatever it happened to need.
///
/// The page of entities the query answers with is no part of it: the request
/// boundary decides that window once and the reader is handed it beside the
/// compiled query.
#[derive(Debug, Clone, TypedBuilder)]
pub struct CompiledTemporalQuery {
    /// Which entities qualify.
    pub entities: EntitySelection,
    /// Which slice of the time axis is read.
    pub window: TemporalWindow,
    /// The interval of the query, where `window` is the rest of it that a page is read
    /// on over; `None` where it is all of it. The filters select an entity, and leave
    /// out its instances, by what it holds in the whole interval (clause 5.7.4.4).
    #[builder(default = None)]
    pub continued: Option<TimeInterval>,
    /// Which attribute instances are returned for each qualifying entity.
    pub instances: InstanceSelection,
    /// How those instances are rendered.
    pub representation: Representation,
    /// Which members of a matching entity's temporal representation reach the
    /// response (clause 4.21 `pick` / `omit`).
    #[builder(default = Default::default())]
    pub projection: ExpandedProjection,
    /// How the matching entities are ordered, when the request asked for an
    /// order at all (clause 5.7.4.3).
    ///
    /// `None` is not "ascending by default": clause 5.5.9 needs a consistent
    /// order across pages whether or not one was requested, so the store's own
    /// stable order stands, and only a requested ordering carries a client
    /// collation into the comparison.
    #[builder(default = Default::default())]
    pub ordering: Option<TemporalEntityOrdering>,
    /// The entities a Context Source contributed a part of under
    /// `splitEntities` (clause 5.7.4.4), which the local read exempts from the
    /// value, geo and scope filters; empty for every other query.
    #[builder(default = Default::default())]
    pub contributed: ContributedEntities,
}

impl CompiledTemporalQuery {
    /// The interval the filters read the instances and the Scope of an entity over.
    #[must_use]
    pub fn filtered_interval(&self) -> TimeInterval {
        self.continued.unwrap_or(self.window.interval)
    }

    /// Whether an entity is left out for the data it doesn't hold: clause 5.7.3.4
    /// removes one whose time series "for all the concerned Attributes" does not
    /// include data in the temporal query interval. A read that names neither an
    /// interval nor an Attribute removes none.
    #[must_use]
    pub const fn removes_entities_without_data(&self) -> bool {
        self.window.interval.is_bounded() || !self.instances.attr_filter.is_empty()
    }

    /// Whether the evolutions this query answers with are written with the
    /// `createdAt` and `modifiedAt` of their instances.
    #[must_use]
    pub const fn written_system_times(&self) -> SysAttrsInclusion {
        self.representation
            .sys_attrs
            .in_temporal_evolution(self.representation.format, self.window.timeproperty)
    }
}
