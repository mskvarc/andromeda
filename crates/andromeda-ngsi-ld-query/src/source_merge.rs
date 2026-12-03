//! Whether an answer of a Context Source can be merged into the Entities a
//! read returns (clause 4.5.5.3).

/// Whether an answer of a Context Source can be merged into the Entities a
/// read returns.
///
/// Clause 4.5.5.3 settles two instances of one Attribute with one `datasetId`
/// that a merge brings together by their `observedAt`, then their
/// `modifiedAt`, so the instances of a read a merge can reach are read with
/// their system times.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceMerge {
    /// No Context Source answer is merged into the Entities the read returns.
    Unmerged,
    /// A Context Source answer can be merged into the Entities the read
    /// returns.
    Merged,
}
