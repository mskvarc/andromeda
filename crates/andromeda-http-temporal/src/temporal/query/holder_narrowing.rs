//! Narrowing what a source answered without the filters of the query, as the source
//! would have (clause 5.7.4.4).
//!
//! A source that stops short of the end of a filtered history is asked for the rest
//! of it without the filters, which select an entity over the window of the query
//! once. What the filters leave out of its instances is judged here, whichever read of
//! the query asked for them.

use crate::temporal::TemporalQueryParameters;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{error::TemporalError, query_reading::QueryReading, service::TemporalService, temporal_invariant::TemporalInvariant};

/// What narrowing the part of a source as the source would have reads.
#[derive(Clone, Copy)]
pub(crate) struct HolderNarrowing<'a> {
    /// The service the filters are judged in.
    pub(crate) service: &'a TemporalService,
    /// The branch the query reads.
    pub(crate) target: &'a ContextTarget,
    /// The client's query, with the admission of its `q`.
    pub(crate) query: &'a AdmittedTemporalRequest,
    /// How its text is read.
    pub(crate) reading: QueryReading<'a>,
}

impl HolderNarrowing<'_> {
    /// Leave out of the `answers` to `asked` at the places `unfiltered`, whose sources
    /// were asked without the filters of the query, what those would have.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] as [`TemporalService::narrow_as_its_holder`] does.
    pub(crate) async fn narrow(
        &self,
        asked: &TemporalQueryParameters,
        unfiltered: &[usize],
        answers: &mut [ForwardedTemporalEntities],
    ) -> Result<(), TemporalError> {
        if unfiltered.is_empty() {
            return Ok(());
        }
        let query = self.query.followed_by(asked).map_err(TemporalInvariant::DerivedQueryFilter)?;
        for (place, answer) in answers.iter_mut().enumerate() {
            if unfiltered.contains(&place) {
                self.service
                    .narrow_as_its_holder(self.target, &query, self.reading, &mut answer.entities)
                    .await?;
            }
        }
        Ok(())
    }
}
