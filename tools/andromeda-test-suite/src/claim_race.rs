//! A registration write of one private tenant of the durable broker, a claim on the `speed` of one Vehicle or on every
//! Vehicle, and a second write sent while the first is still uncommitted: another registration write, or an Entity
//! write the claim covers.
//!
//! A session holds the tenant's context source change clock, which a registration write advances in the statement it
//! commits with, after every other statement it runs. The first write is sent, and the second once a session of the
//! tenant's database waits on a lock, which before the second is sent only the first write does. The hold ends once a
//! second session waits too, a registration write on the claims the first holds or on the clock, an Entity write on
//! the claims, so the second write arrives before the first commits, whatever order the broker then puts them in.

use crate::{
    broker_role::BrokerRole,
    change_clock_lock::change_clock_lock,
    config::SuiteConfig,
    config_error::ConfigError,
    database_name::DatabaseName,
    eventually::{Arrivals, Poll, TimedOut, eventually},
    namespace::{Namespace, NamespaceError},
    row_hold::{RowHold, RowHoldError},
    server_backends::{BackendScope, ServerBackends, ServerBackendsError},
};
use futures::join;
use ngsi_ld::{
    model::{BuildError, EntityId, EntityTypeName, Input},
    registration::{CSourceRegistration, EntityInfo, Problem, RegistrationId, RegistrationInfo, RegistrationMode},
};
use std::{future::Future, time::Duration};

/// How long the change clock is held: long enough for both writes to queue on a loaded stack, and within the broker's
/// request deadline.
const HELD_FOR: Duration = Duration::from_secs(8);

/// The Attribute every registration of a race claims.
const CLAIMED_ATTRIBUTE: &str = "speed";

/// Why a race could not be run.
#[derive(Debug, thiserror::Error)]
pub enum ClaimRaceError {
    /// The stack names no unreachable origin to register.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The Vehicle's identifier or type could not be made.
    #[error(transparent)]
    Namespace(#[from] NamespaceError),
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

/// The `speed` of one Vehicle of a namespace, which the registrations of a race claim.
#[derive(Debug, Clone)]
pub struct ClaimedSpeed {
    /// The Vehicle.
    vehicle: EntityId,
    /// The Vehicle's type.
    vehicle_type: EntityTypeName,
    /// The endpoint every registration names, which no request reaches.
    endpoint: String,
}

impl ClaimedSpeed {
    /// The `speed` of the Vehicle `race` of `namespace`.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimRaceError`] when the stack names no unreachable origin or the Vehicle cannot be named.
    pub fn of(namespace: &Namespace) -> Result<ClaimedSpeed, ClaimRaceError> {
        Ok(ClaimedSpeed {
            vehicle: namespace.urn("Vehicle", "race")?,
            vehicle_type: namespace.entity_type("Vehicle")?,
            endpoint: SuiteConfig::get().map_err(Clone::clone)?.unreachable_origin().as_str().to_owned(),
        })
    }

    /// The Vehicle whose `speed` is claimed.
    #[must_use]
    pub const fn vehicle(&self) -> &EntityId {
        &self.vehicle
    }

    /// The type of the Vehicle whose `speed` is claimed.
    #[must_use]
    pub const fn vehicle_type(&self) -> &EntityTypeName {
        &self.vehicle_type
    }

    /// The registration `id` in `mode` of every Vehicle of the namespace, by its type alone.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when the registration is not valid.
    pub fn type_registration(&self, id: &RegistrationId, mode: RegistrationMode) -> Result<CSourceRegistration<Input>, BuildError<Problem>> {
        let information = RegistrationInfo::builder().entities([EntityInfo::new(self.vehicle_type.clone())]).build()?;
        CSourceRegistration::builder(self.endpoint.as_str())
            .id(id.clone())
            .information([information])
            .mode(mode)
            .build()
    }

    /// The registration `id` in `mode` of the Vehicle by its id and of its `speed`.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when the registration is not valid.
    pub fn registration(&self, id: &RegistrationId, mode: RegistrationMode) -> Result<CSourceRegistration<Input>, BuildError<Problem>> {
        let information = RegistrationInfo::builder()
            .entities([EntityInfo::new(self.vehicle_type.clone()).with_id(self.vehicle.clone())])
            .property_names([CLAIMED_ATTRIBUTE])
            .build()?;
        CSourceRegistration::builder(self.endpoint.as_str())
            .id(id.clone())
            .information([information])
            .mode(mode)
            .build()
    }
}

/// Runs `first`, and `second` once a session of `database` waits on its held change clock, answering both.
///
/// # Errors
///
/// Returns [`ClaimRaceError`] when the clock cannot be held, the sessions cannot be counted, or the writes do not both
/// queue while it is held.
pub async fn sent_while_uncommitted<First, Second>(
    database: &DatabaseName,
    first: First,
    second: Second,
) -> Result<(First::Output, Second::Output), ClaimRaceError>
where
    First: Future,
    Second: Future,
{
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    let waiters = BackendScope::LockWaiters(database.clone());
    let hold = RowHold::seize(BrokerRole::Durable, database, change_clock_lock(), HELD_FOR).await?;
    let second_queued = async {
        queued(&backends, &waiters, 1).await?;
        let (second, released) = join!(second, async {
            queued(&backends, &waiters, 2).await?;
            Ok::<(), ClaimRaceError>(hold.release().await?)
        });
        released?;
        Ok::<Second::Output, ClaimRaceError>(second)
    };
    let (first, second) = join!(first, second_queued);
    Ok((first, second?))
}

/// Waits until `awaited` sessions `waiters` covers wait on a lock, for as long as the clock is held.
async fn queued(backends: &ServerBackends, waiters: &BackendScope, awaited: usize) -> Result<(), ClaimRaceError> {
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

#[cfg(test)]
mod tests {
    use crate::{claim_race::ClaimedSpeed, namespace::Namespace};
    use googletest::prelude::*;
    use ngsi_ld::registration::{EntityInfo, RegistrationMode};

    #[gtest]
    fn a_claim_names_the_vehicle_by_id_and_its_speed_in_the_mode_given() -> Result<()> {
        let namespace = Namespace::fresh();
        let speed = ClaimedSpeed {
            vehicle: namespace.urn("Vehicle", "race")?,
            vehicle_type: namespace.entity_type("Vehicle")?,
            endpoint: "http://source.test/".to_owned(),
        };
        let registration = speed.registration(&namespace.registration_id(1)?, RegistrationMode::Redirect)?;
        let information = registration.information().first().or_fail()?;
        expect_that!(registration.mode(), some(eq(RegistrationMode::Redirect)));
        expect_that!(information.entities().first().and_then(EntityInfo::id), some(eq(&speed.vehicle)));
        verify_that!(
            information.property_names().iter().map(ToString::to_string).collect::<Vec<_>>(),
            elements_are![eq("speed")]
        )
    }

    #[gtest]
    fn a_type_claim_names_every_vehicle_by_its_type_and_no_attribute() -> Result<()> {
        let namespace = Namespace::fresh();
        let speed = ClaimedSpeed {
            vehicle: namespace.urn("Vehicle", "race")?,
            vehicle_type: namespace.entity_type("Vehicle")?,
            endpoint: "http://source.test/".to_owned(),
        };
        let registration = speed.type_registration(&namespace.registration_id(1)?, RegistrationMode::Redirect)?;
        let information = registration.information().first().or_fail()?;
        let entity = information.entities().first().or_fail()?;
        expect_that!(registration.mode(), some(eq(RegistrationMode::Redirect)));
        expect_that!(entity.id(), none());
        expect_that!(information.property_names(), is_empty());
        verify_that!(information.relationship_names(), is_empty())
    }
}
