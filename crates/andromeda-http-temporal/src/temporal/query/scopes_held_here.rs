//! The Scopes this broker holds of the entities a query answers with what a Context
//! Source has of them alone (clauses 4.18 and 5.7.4.4).
//!
//! Clause 5.7.4.4 selects an entity by its Attribute instances in the window, so the
//! local read answers none of a part without one. The Scope of that part is the
//! entity's all the same: the latest one any holder has is in force when the window
//! opens (clause 4.18), and this broker needn't ask anyone for its own.
//!
//! A query with a `scopeQ` takes none here. A split one has gathered the Scopes of
//! every part to judge it. Of one that isn't split each holder judges its own part, so
//! an entity a source selected by its Scope isn't answered with another.

use crate::temporal::{ProblemResponse, ResultInstanceExt, query::in_effect_gathering::GatheringRequest};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
    temporal::scope_standing::ScopeStanding,
};
use andromeda_temporal::{query_reading::QueryReading, service::TemporalService};
use std::collections::HashSet;

/// Which of the merged entities take the Scopes held here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeJoining {
    /// None: the answer has no use for a Scope, or the query judged them.
    Nothing,
    /// Those of the page, once it is cut.
    ThePage,
    /// All, before the page is cut: the projection keeps neither the `id` nor the
    /// `type`, so the Scope may be the one member that keeps an entity in the answer.
    EveryEntity,
}

impl ScopeJoining {
    /// Which ones the query of `gathering` has take them, `projection` being the
    /// members it keeps.
    ///
    /// # Errors
    ///
    /// The classified failure of expanding a name of `attrs`, `pick` or `omit`.
    pub(super) async fn of(
        service: &TemporalService,
        gathering: GatheringRequest<'_>,
        projection: &ExpandedProjection,
    ) -> Result<ScopeJoining, ProblemResponse> {
        let query = gathering.query;
        let lists_instances = query.params.parse_format().is_ok_and(|format| !TemporalFormat::is_aggregated(&format));
        if !lists_instances || query.params.scope_q.is_some() {
            return Ok(ScopeJoining::Nothing);
        }
        let standing = service.scope_standing(query.params, query.context).await.with_instance(query.instance)?;
        Ok(match standing {
            ScopeStanding::LeftOut => ScopeJoining::Nothing,
            ScopeStanding::Kept if projection.keeps(&ExpandedProjectionTerm::Id) || projection.keeps(&ExpandedProjectionTerm::Type) => ScopeJoining::ThePage,
            ScopeStanding::Kept => ScopeJoining::EveryEntity,
        })
    }
}

/// Give each of `entities` that is none of `held_here`, the ones the local read found a
/// part of, the Scopes this broker holds of it in the window of the query.
///
/// # Errors
///
/// The classified failure of compiling the query or of reading the Scopes.
pub(super) async fn join_scopes_held_here(
    service: &TemporalService,
    gathering: GatheringRequest<'_>,
    held_here: &HashSet<Identifier>,
    entities: &mut [TemporalHistory],
) -> Result<(), ProblemResponse> {
    let query = gathering.query;
    let reading = QueryReading {
        context: query.context,
        language_targeting: query.language_targeting,
    };
    service
        .join_scopes_held_here(gathering.target, query.params, reading, held_here, entities)
        .await
        .with_instance(query.instance)
}
