//! How reading or selecting one page of a snapshot entity capture ended.

use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;

/// One page of a capture: the entities it holds, as `T` holds each, or the
/// result the query ends with because the page could not be taken whole.
pub(super) enum PageOutcome<T> {
    /// The page's entities.
    Entities(Vec<T>),
    /// The query's result: the page could not be read or captured whole.
    Ended(ExecutionResultDetails),
}
