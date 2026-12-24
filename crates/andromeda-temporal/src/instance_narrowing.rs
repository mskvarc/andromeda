//! When `q` and the geo-query of a temporal query leave out instances of an Entity
//! held in several parts (clause 5.7.4.4).
//!
//! The `datasetId`s keep theirs of the merged Entity in either case: a version held
//! here in a dataset the query does not name stands in place of an earlier one a
//! source answered of a named dataset.

use crate::split_narrowing::SplitNarrowing;

/// Where the instances of a merged Entity are narrowed.
///
/// It decides which versions of an instance meet: a version its holder left out
/// of its part never displaces another holder's, and one that was merged first
/// does, and is then left out itself.
#[derive(Debug, Clone, Copy)]
pub enum InstanceNarrowing<'n> {
    /// Every holder, this broker included, narrows its own part by the filters,
    /// and what is left of the parts is merged.
    ByEachHolder,
    /// The parts are merged whole, and the instances of the merged Entity are
    /// narrowed as this says, as for a filter of a query with `splitEntities`.
    AfterTheMerge(&'n SplitNarrowing),
}
