//! How far a paged history read keeps each attribute stream (clause 6.3.10).

use chrono::{DateTime, Utc};

/// How far a history read whose page has a direction keeps each stream; a
/// read that pages no stream keeps every instance its page selects whatever
/// the bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamBound {
    /// Each stream up to the edge of its own page, every row saying whether
    /// its stream runs on beyond it: the page read whole before it is cut,
    /// and the read of one Entity.
    OwnEdge,
    /// Every stream to the page's common cut, settled from the edges of every
    /// stream before the read: forwards every instance at or before it,
    /// backwards every instance at or after it, and every instance of the
    /// window when no stream was cut (`None`), each stream then fitting its
    /// own page. The rows carry no extent of their own.
    CommonCut(Option<DateTime<Utc>>),
}
