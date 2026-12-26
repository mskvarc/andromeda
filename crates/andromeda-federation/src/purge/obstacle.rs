//! Why a registration's part of a purge can't be carried out, whatever its source holds
//! (clauses 4.3.6.1 and 5.6.21.4).

use thiserror::Error;

/// What keeps a purge from being sent under a registration that offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PurgeObstacle {
    /// The source has to tell the entities first, and a registration that takes part
    /// advertises no query for them.
    #[error("the context source has to be queried for the entities first, and not every registration of it that takes part advertises a query for them")]
    QueryNotAdvertised,
    /// The filters read what several registrations of the source delete of the entity, and
    /// no one request deletes it all: they differ in their `datasetId`s, or in what the
    /// source is sent beside the request.
    #[error(
        "the filters read what several registrations of the context source delete of the entity, and these differ too much for one request to delete all of it"
    )]
    SeparateRequests,
}
