//! The Scopes this broker holds of the entities a capture has from Context Sources
//! alone (clauses 4.18, 5.7.4.4 and 5.16.1.4).
//!
//! Clause 5.7.4.4 selects an entity by its Attribute instances in the window, so the
//! read of what is held here answers none of a part without one. The Scope of that
//! part is the entity's all the same, and Query Temporal Evolution of Entities answers
//! it, so the Snapshot holds it.
//!
//! The latest Scope any holder has is in force when the window opens (clause 4.18) and
//! ends every older one, whichever pass answers it. The Scopes held here therefore join
//! where those of the sources are stored: with the instances where one page holds every
//! part of an entity, and once every source is read where they are held apart.

use crate::executor::{merged_page::OtherPages, temporal_capture::TemporalCapture};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{error::TemporalError, query_reading::QueryReading, service::TemporalService};

/// Whether a page stores the Scopes of its entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageScopes {
    /// It does: it holds what every holder has of them.
    Stored,
    /// They are held apart, for a later page to store.
    HeldApart,
}

/// Where the Scopes held here of an entity the sources alone answered are read: `live`,
/// or `None` where the result of `params` takes none.
///
/// A query whose lists leave the Scope out has no use for them. One with a `scopeQ`
/// takes none either: a split one has gathered the Scopes of every part to judge it, and
/// of any other each holder judges its own part, so an entity a source selected by its
/// Scope isn't stored with another.
///
/// # Errors
///
/// Returns [`TemporalError`] when a name of the lists does not expand.
pub(super) async fn scopes_taken_here<'t>(
    temporal: &TemporalService,
    live: &'t ContextTarget,
    params: &AdmittedTemporalRequest,
    context: &ContextSpec,
) -> Result<Option<&'t ContextTarget>, TemporalError> {
    if params.scope_q.is_some() {
        return Ok(None);
    }
    Ok(match temporal.scope_standing(params, context).await? {
        ScopeStanding::Kept => Some(live),
        ScopeStanding::LeftOut => None,
    })
}

/// Give each of `merged`, the entities of a page beside `others`, the Scopes held here
/// in the window of `capture`, where no page read a part of it here. One statement
/// reads them all, and none is sent for a page that stores no Scope or has no such
/// entity.
///
/// # Errors
///
/// Returns [`TemporalError`] when they cannot be read.
pub(super) async fn join_scopes_held_here(
    temporal: &TemporalService,
    capture: &TemporalCapture<'_>,
    others: &OtherPages<'_>,
    merged: &mut [TemporalHistory],
) -> Result<(), TemporalError> {
    let (Some(live), PageScopes::Stored) = (capture.scopes_here, others.scopes) else {
        return Ok(());
    };
    let reading = QueryReading {
        context: capture.context,
        language_targeting: temporal.language_targeting(),
    };
    temporal
        .join_scopes_held_here(live, capture.params, reading, others.before.holders.here(), merged)
        .await
}
