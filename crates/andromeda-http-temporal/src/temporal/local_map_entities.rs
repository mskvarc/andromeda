//! Where the entities a temporal `EntityMap` attributes to this broker come
//! from (clauses 5.2.39 and 5.5.14).
//!
//! The two temporal reads that run under a map (Query Temporal Evolution of
//! Entities and Retrieve Temporal Evolution of an Entity) differ only in how
//! the histories this broker holds itself are listed, so that difference alone
//! is what this module owns; the recording built on it is the same for both and
//! belongs to the map policy.

use crate::{error::TemporalResultExt, history_read::TemporalHistoryRead};
use andromeda_entity_map::recording::{LocalMapEntities, MapListing};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{candidate_filters::CandidateFilters, page_window::PageWindow, temporal::contributed_entities::ContributedEntities};
use andromeda_temporal::{candidate_listing::CandidateListing, query_reading::QueryReading};
use axum::http::Uri;

/// Where the histories a temporal map attributes to this broker come from.
///
/// Listing them is not free for a query: it costs a pass over the temporal
/// catalogue, so the source is described here and read only when the recording
/// asks for it.
pub(crate) enum LocalHistoryEntities<'a> {
    /// The single history a retrieval held locally, if it held one.
    Retrieved(Option<&'a Identifier>),
    /// Every history a query matched locally, which is the whole result and not
    /// merely the page (clause 5.5.14), together with the Linked Entities the
    /// clause 4.5.23 join reached, which belong to the same unitary request.
    Queried {
        /// The read the identifiers are listed through.
        read: &'a TemporalHistoryRead<'a>,
        /// The Linked Entities the join resolved.
        linked: &'a [Identifier],
        /// The request URI a failed listing names.
        instance: &'a Uri,
    },
}

impl LocalMapEntities for LocalHistoryEntities<'_> {
    type Error = ProblemResponse;

    // Both purposes list alike: a split entity whose part held here fails the
    // filters alone enters the map through the source that answered another
    // part of it (clause 5.7.4.4).
    async fn identifiers(&self, _listing: MapListing) -> Result<Vec<Identifier>, ProblemResponse> {
        match *self {
            LocalHistoryEntities::Retrieved(entity_id) => Ok(entity_id.cloned().into_iter().collect()),
            LocalHistoryEntities::Queried { read, linked, instance } => {
                // Clause 5.5.14: the map fixes every entity the request matched,
                // whatever page (offset or cursor) the query itself answers
                // with, so the identifier pass reads the whole result.
                let mut identifiers = read
                    .service
                    .query_ids(
                        read.target,
                        read.params,
                        &PageWindow::unbounded(),
                        QueryReading {
                            context: read.context,
                            language_targeting: read.language_targeting,
                        },
                        CandidateListing {
                            filters: CandidateFilters::Applied,
                            contributed: ContributedEntities::default(),
                        },
                    )
                    .await
                    .with_instance(instance)?;
                identifiers.extend(linked.iter().cloned());
                identifiers.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
                identifiers.dedup();
                Ok(identifiers)
            }
        }
    }
}
