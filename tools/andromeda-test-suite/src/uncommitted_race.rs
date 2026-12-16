//! Two writes of one private tenant of the durable broker, the second sent while the first is still uncommitted.
//!
//! A session holds the tenant's context source change clock, which a registration write advances in the statement it
//! commits with, after every other statement it runs. The first write is sent, and the second once a session of the
//! tenant's database waits on a lock, which before the second is sent only the first write does. The hold ends once a
//! second session waits too, on a lock the first write holds or on the clock, or as long after as a race keeps it, so the
//! second write arrives before the first commits, whatever order the broker then puts them in.

use crate::{
    broker_role::BrokerRole,
    change_clock_lock::change_clock_lock,
    database_name::DatabaseName,
    eventually::{Arrivals, Poll, TimedOut, eventually},
    row_hold::{RowHold, RowHoldError},
    server_backends::{BackendScope, ServerBackends, ServerBackendsError},
};
use futures::join;
use std::{future::Future, time::Duration};
use tokio::time::sleep;

/// How long the change clock is held at most before both writes queue: long enough for both to queue on a loaded stack,
/// and with the time it is kept after within the broker's request deadline.
const HELD_FOR: Duration = Duration::from_secs(8);

/// Why a race could not be run.
#[derive(Debug, thiserror::Error)]
pub enum UncommittedRaceError {
    /// The change clock could not be held.
    #[error(transparent)]
    Hold(#[from] RowHoldError),
    /// The sessions of the tenant's database could not be counted.
    #[error(transparent)]
    Backends(#[from] ServerBackendsError),
    /// The writes did not both queue while the clock was held.
    #[error("the writes did not queue on the held change clock")]
    NotQueued(#[from] TimedOut<Arrivals>),
}

/// Runs `first`, and `second` once a session of `database` waits on its held change clock, answering both.
///
/// # Errors
///
/// Returns [`UncommittedRaceError`] when the clock cannot be held, the sessions cannot be counted, or the writes do not both
/// queue while it is held.
pub fn sent_while_uncommitted<First, Second>(
    database: &DatabaseName,
    first: First,
    second: Second,
) -> impl Future<Output = Result<(First::Output, Second::Output), UncommittedRaceError>>
where
    First: Future,
    Second: Future,
{
    sent_while_held(database, first, second, Duration::ZERO)
}

/// Runs `first`, and `second` once a session of `database` waits on its held change clock, and keeps the clock held for
/// `kept` once both writes wait, answering both.
///
/// # Errors
///
/// Returns [`UncommittedRaceError`] as [`sent_while_uncommitted`] does.
pub async fn sent_while_held<First, Second>(
    database: &DatabaseName,
    first: First,
    second: Second,
    kept: Duration,
) -> Result<(First::Output, Second::Output), UncommittedRaceError>
where
    First: Future,
    Second: Future,
{
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    let waiters = BackendScope::LockWaiters(database.clone());
    let hold = RowHold::seize_until_released(BrokerRole::Durable, database, change_clock_lock(), HELD_FOR + kept).await?;
    let second_queued = async {
        queued(&backends, &waiters, 1).await?;
        let (second, released) = join!(second, async {
            queued(&backends, &waiters, 2).await?;
            sleep(kept).await;
            Ok::<(), UncommittedRaceError>(hold.release().await?)
        });
        released?;
        Ok::<Second::Output, UncommittedRaceError>(second)
    };
    let (first, second) = join!(first, second_queued);
    Ok((first, second?))
}

/// Waits until `awaited` sessions `waiters` covers wait on a lock, for as long as the clock is held.
async fn queued(backends: &ServerBackends, waiters: &BackendScope, awaited: usize) -> Result<(), UncommittedRaceError> {
    eventually(HELD_FOR, || async {
        match backends.count(waiters).await {
            Ok(count) => {
                let held = usize::try_from(count).unwrap_or(usize::MAX);
                if held >= awaited {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending(Arrivals { held, awaited })
                }
            }
            Err(error) => Poll::Ready(Err(error)),
        }
    })
    .await??;
    Ok(())
}
