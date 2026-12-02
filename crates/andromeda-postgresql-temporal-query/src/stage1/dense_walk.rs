//! How far a candidate step trusts the walk in place of its candidates.
//!
//! Some candidate reads cost what they read rather than what the filter
//! keeps, so a page whose filter most Evolutions pass is cheaper walked than
//! cut from them. Such a step names a dense walk: the most Evolutions a page
//! walks from where it starts, its short walk included, when the short walk's
//! matches project the page full within them.

/// The dense walk of a candidate step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DenseWalk {
    /// The most Evolutions walked from where the page starts, the short
    /// walk's included.
    pub(super) visits: u32,
    /// Whether a page needing more matches than the short walk visits
    /// Evolutions keeps the short walk to project it.
    pub(super) beyond_short_walk: BeyondShortWalk,
}

/// Whether a page the short walk cannot fill keeps the short walk for its
/// projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BeyondShortWalk {
    /// The short walk runs to project the page, since the step's candidates
    /// cost the same however deep the page starts.
    Projected,
    /// The page holds no short walk and its candidates decide alone.
    Unprojected,
}
