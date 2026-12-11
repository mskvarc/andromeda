//! Where one attribute stream's page ends, as a paged temporal read finds it
//! before it reads any value (clause 6.3.10).
//!
//! A page whose streams can be cut settles its common cut, its refusal of an
//! edge group too large and the range it reports from one record per stream,
//! so the history it then reads is already bounded by the cut.

use crate::temporal::StreamExtent;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use chrono::{DateTime, Utc};

/// The page edge of one attribute stream that holds an instance in the
/// window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEdgeRecord {
    /// The expanded name of the attribute the stream belongs to.
    pub attribute_name: AttributeName,
    /// The `datasetId` of the stream's instances, absent for the default
    /// instance.
    pub dataset_id: Option<Identifier>,
    /// The stream's first instant in the window in the direction of the page:
    /// the least recent forwards, the most recent backwards.
    pub first: DateTime<Utc>,
    /// Where the stream's page ends, absent when the stream holds fewer
    /// instances than the page counts.
    pub edge: Option<StreamEdge>,
    /// The instances on the inclusive lower bound of an `after` or `between`
    /// window, which a forward page reads beside its edge without counting
    /// them (clause 4.11); 0 on every other page. Counted up to the cap the
    /// read counts groups to.
    pub lower_group: u64,
}

/// Where one stream's page ends: the instant of its last counted instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamEdge {
    /// The instant of the page's last counted instance.
    pub instant: DateTime<Utc>,
    /// The instances of the stream sharing that instant, counted up to the
    /// cap the read counts groups to.
    pub group: u64,
    /// Whether the stream holds instances in the window beyond the edge.
    pub extent: StreamExtent,
}
