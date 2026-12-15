//! The `speed` of one Vehicle of a namespace, which the registrations of a race claim, by the Vehicle's id or by its
//! type alone.

use crate::{
    config::SuiteConfig,
    config_error::ConfigError,
    namespace::{Namespace, NamespaceError},
};
use ngsi_ld::{
    model::{BuildError, EntityId, EntityTypeName, Input},
    registration::{CSourceRegistration, EntityInfo, Problem, RegistrationId, RegistrationInfo, RegistrationMode},
};

/// The Attribute every registration of a race claims.
const CLAIMED_ATTRIBUTE: &str = "speed";

/// Why the claimed `speed` could not be named.
#[derive(Debug, thiserror::Error)]
pub enum ClaimedSpeedError {
    /// The stack names no unreachable origin to register.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The Vehicle's identifier or type could not be made.
    #[error(transparent)]
    Namespace(#[from] NamespaceError),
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
    /// Returns [`ClaimedSpeedError`] when the stack names no unreachable origin or the Vehicle cannot be named.
    pub fn of(namespace: &Namespace) -> Result<ClaimedSpeed, ClaimedSpeedError> {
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

#[cfg(test)]
mod tests {
    use crate::{claimed_speed::ClaimedSpeed, namespace::Namespace};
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
