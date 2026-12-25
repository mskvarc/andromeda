//! How much of each Context Source's answer a forwarded temporal read asks for, and as what.

use crate::{
    forwarded_query::client_query::ClientQuery,
    instance_budget::InstanceBudget,
    linked_pages::LinkedPages,
    read_fan_out::ForwardedRead,
    result_budget::ResultBudget,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::info::RegistrationInfo, temporal::temporal_body::EvolutionShape};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;

/// An explicit page to request independently from every matching context
/// source of a temporal query.
///
/// Ordinary distributed reads walk every source's answer instead, because the
/// broker applies the client's page after aggregation. Durable range consumers
/// use it to page through every source themselves without repeatedly reading
/// the whole merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePage {
    /// Maximum number of results requested from each source.
    pub limit: u32,
    /// Number of source-local results skipped before this page.
    pub offset: u32,
}

/// How much of each matching source's answer a forwarded temporal query reads.
#[derive(Debug, Clone, Copy)]
pub enum SourcePaging<'a> {
    /// Every page each source links with `next` (clauses 4.3.6.7 and
    /// 5.5.9.1), gathered under the request's budget (clause 4.12), so the
    /// client's page is cut from the whole merge.
    Walk(&'a ResultBudget),
    /// One explicit page from every source, for a consumer that pages through
    /// the sources itself and charges every page of one request to the same
    /// budget (clause 4.12).
    Page {
        /// The page every source is asked for that `linked` holds none of.
        page: SourcePage,
        /// The next pages the sources named on the page before, each asked for as
        /// its source named it (clause 6.3.10).
        linked: &'a LinkedPages,
        /// The budget of the request the page belongs to.
        budget: &'a ResultBudget,
    },
    /// Every page each source links with `next`, each asked for the
    /// normalized instances of its history and read to the end of the window
    /// past every clause 6.3.10 partial answer, under the request's entity and
    /// instance budgets (clause 4.12).
    ///
    /// Clause 5.7.4.4 makes the aggregated representation of an entity held in
    /// several parts an aggregate "of Attribute instances" of the aggregated
    /// entity, which no source's own aggregate is, so the instances are what
    /// the broker gathers and aggregates itself.
    WalkHistory {
        /// The budgets of the request.
        budget: HistoryBudget<'a>,
        /// Whether the read has a use for the Scope. One that keeps it is answered
        /// the whole of it, that of an entity a source first answers over the rest
        /// of the window asked for apart.
        scope: ScopeStanding,
    },
    /// Every page each source links with `next`, each asked for the Scope history
    /// of its entities as the query states it, under the request's entity and
    /// instance budgets (clause 4.12): no `lastN` bounds that history.
    WalkScope(HistoryBudget<'a>),
}

/// The budgets a forwarded temporal query reads its sources' history to the
/// end under.
#[derive(Debug, Clone, Copy)]
pub struct HistoryBudget<'a> {
    /// The most entities the sources may answer with together.
    pub entities: &'a ResultBudget,
    /// The most attribute instances the sources may answer with together.
    pub instances: &'a InstanceBudget,
}

/// Which representation a source is asked to answer a temporal query in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemporalAnswer {
    /// The representation the client asked for, so the source's answer merges
    /// with the local one as it is.
    AsRequested,
    /// The normalized instances of the window, each carrying the instant it is
    /// positioned on, whatever the client asked for.
    Instances,
    /// The Scope history beside the instances the query asks for. Clause 4.3.6.1
    /// has a source asked for what its registration declares alone, so one that
    /// declares Attributes offers no Scope.
    Scope,
}

impl TemporalAnswer {
    /// The shape a source asked for this under `client`'s query answers a
    /// Temporal Evolution in.
    pub(crate) fn shape(self, client: ClientQuery<'_>) -> EvolutionShape {
        match self {
            TemporalAnswer::AsRequested => client.evolution_shape(),
            TemporalAnswer::Instances | TemporalAnswer::Scope => EvolutionShape::Instances,
        }
    }

    /// Whether the information `block` offers what `client` is asked for. The
    /// Attributes it declares are matched to the ones asked for apart. A block that
    /// names the Scope among them is asked for it by its name, which a query takes
    /// in `attrs` (Table 6.18.3.2-1) and a retrieval does not (Table 6.19.3.1-1).
    pub(crate) fn is_offered_by(self, block: &RegistrationInfo, client: ClientQuery<'_>) -> bool {
        match self {
            TemporalAnswer::AsRequested | TemporalAnswer::Instances => true,
            TemporalAnswer::Scope => {
                let named = match client {
                    ClientQuery::TemporalQuery(_) => block.attribute_names().any(AttributeName::is_scope),
                    ClientQuery::TemporalRetrieve { .. }
                    | ClientQuery::EntityQuery(_)
                    | ClientQuery::LinkedEntityQuery(_)
                    | ClientQuery::EntityRetrieve { .. } => false,
                };
                named || block.attribute_names().next().is_none()
            }
        }
    }
}

impl SourcePaging<'_> {
    /// The explicit page to request, when the consumer pages itself.
    #[must_use]
    pub const fn explicit_page(&self) -> Option<SourcePage> {
        match self {
            SourcePaging::Walk(_) | SourcePaging::WalkHistory { .. } | SourcePaging::WalkScope(_) => None,
            SourcePaging::Page { page, .. } => Some(*page),
        }
    }

    /// The reads that ask the source of `registration` for the pages it named
    /// itself, `None` where it is asked for a page the consumer or a walk names.
    pub(crate) fn linked_reads(&self, registration: &Identifier) -> Option<Vec<ForwardedRead>> {
        match self {
            SourcePaging::Walk(_) | SourcePaging::WalkHistory { .. } | SourcePaging::WalkScope(_) => None,
            SourcePaging::Page { linked, .. } => linked.reads_of(registration),
        }
    }

    /// The representation each source is asked to answer in.
    pub(crate) const fn temporal_answer(&self) -> TemporalAnswer {
        match self {
            SourcePaging::Walk(_) | SourcePaging::Page { .. } => TemporalAnswer::AsRequested,
            SourcePaging::WalkHistory { .. } => TemporalAnswer::Instances,
            SourcePaging::WalkScope(_) => TemporalAnswer::Scope,
        }
    }
}
