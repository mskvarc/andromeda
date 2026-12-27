//! What a tenant's service holds its reads to: how many requests one operation
//! sends at once, how much a query gathers, and how much an entity of an answer
//! holds.

use crate::{FederationService, aggregation_gathering::AggregationGathering, result_budget::ResultLimits};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use std::num::{NonZeroU32, NonZeroUsize};

impl FederationService {
    /// The most forwarded requests one operation has in flight at once
    /// (`federation.forwarding.max_concurrent`).
    #[must_use]
    pub const fn forwarding_concurrency(&self) -> NonZeroUsize {
        self.csr_concurrency
    }

    /// The limits one federated query is held to before it is refused with
    /// `TooManyResults` (clause 4.12): the distinct entities it gathers from
    /// the local store and its context sources together, and the rows its
    /// sources send, duplicates included.
    #[must_use]
    pub const fn result_limits(&self) -> ResultLimits {
        self.result_limits
    }

    /// Most attribute instances one federated temporal query gathers from the
    /// context sources whose history it reads to the end, before it is refused
    /// with `TooManyResults` (clause 4.12).
    #[must_use]
    pub const fn max_query_instances(&self) -> NonZeroU32 {
        self.max_query_instances
    }

    /// How a distributed temporal query asking for an aggregated
    /// representation gathers the instances of the entities held in more than
    /// one part (clause 5.7.4.4).
    #[must_use]
    pub const fn aggregation_gathering(&self) -> AggregationGathering {
        self.aggregation_gathering
    }

    /// The most JSON values one entity a peer sends may hold, a history each
    /// instance (clause 6.3.2).
    #[must_use]
    pub const fn received_entity_values(&self) -> JsonValueLimit {
        self.client.answers.entity_values()
    }
}
