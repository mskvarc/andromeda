//! The background catch-up of the index, which reads the store without
//! holding where the index stands.
//!
//! Its reads wait for the tenant's background connection, which other
//! background work may hold for long, so a geo query never waits for them.
//! A read is taken in only when the index still stands at the horizon it
//! started from.

use crate::{
    error::EntityError,
    port::spatial_snapshot::{BoundedChangeRead, ChangeHorizon},
    spatial_watermark::{CatchUpPass, QUERY_CATCH_UP_BOUND, SpatialWatermark, Step, application::BacklogApplication, standing::Standing},
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, atomic::Ordering},
};

impl SpatialWatermark {
    /// Run one background catch-up pass.
    ///
    /// A current index takes in what changed with one bounded step. An index
    /// with more waiting, or that such a step finds behind, takes the backlog
    /// in with one unbounded read, during which every geo query is answered by
    /// the store in full. An index a geo query asked for and no rebuild has
    /// seeded is seeded by one; what was written while it read the store, the
    /// next query or catch-up takes in. An index no geo query asked for is
    /// left alone, and the pass reads nothing.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store cannot be read. An
    /// index behind stays behind.
    pub async fn catch_up(&self) -> Result<CatchUpPass, EntityError> {
        let standing = self.state.lock().await.standing.clone();
        let horizon = match standing {
            Standing::Unasked => return Ok(CatchUpPass::Settled),
            Standing::Unseeded => {
                self.rebuild().await?;
                return Ok(CatchUpPass::Settled);
            }
            Standing::Behind(horizon) => horizon,
            Standing::Current(horizon) => match self.background_step(&horizon).await? {
                Step::CaughtUp => return Ok(CatchUpPass::Settled),
                Step::Behind => horizon,
            },
        };
        let round = self.arrivals.load(Ordering::SeqCst);
        self.trigger.reading();
        let read = self.sources.background.locations_changed_since(&horizon).await?;
        let application = BacklogApplication {
            index: Arc::clone(&self.index),
            placement: self.placement.clone(), // clone: the blocking worker owns everything it reads
            read,
            round,
            state: Arc::clone(&self.state),
        };
        self.executor.execute(vec![Box::new(application)], NonZeroUsize::MIN).await?;
        Ok(CatchUpPass::MoreMayRemain)
    }

    /// Read the changes above `horizon` through the background source when at
    /// most [`QUERY_CATCH_UP_BOUND`] entities changed, holding nothing while
    /// it reads, and take them in when the index still stands at `horizon`.
    ///
    /// A query that stepped the index past `horizon` meanwhile took in a read
    /// at least as recent as this one, so this read is dropped. An index a
    /// query found behind meanwhile is left to the backlog read.
    async fn background_step(&self, horizon: &ChangeHorizon) -> Result<Step, EntityError> {
        let round = self.arrivals.load(Ordering::SeqCst);
        self.trigger.reading();
        let read = self.sources.background.locations_changed_within(horizon, QUERY_CATCH_UP_BOUND).await?;
        let mut state = self.state.lock_arc().await;
        match &state.standing {
            Standing::Current(standing) if standing == horizon => {}
            Standing::Behind(_) => return Ok(Step::Behind),
            Standing::Current(_) | Standing::Unasked | Standing::Unseeded => return Ok(Step::CaughtUp),
        }
        match read {
            BoundedChangeRead::Exceeded => {
                state.fell_behind();
                Ok(Step::Behind)
            }
            BoundedChangeRead::Within(read) => {
                self.take_in(state, read, round).await?;
                Ok(Step::CaughtUp)
            }
        }
    }
}
