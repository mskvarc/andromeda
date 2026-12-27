//! The registrations that gave one reading of Linked Entities no response.
//!
//! A source that takes no query is asked for one Entity at a time, and one that doesn't
//! respond would cost the reading a timeout for each. So a registration that got no
//! response is sent no other request of the reading, and reported once. An answer in the
//! cache needs no request, and another registration of the same endpoint may be answered:
//! it has a timeout and a cooldown of its own.

use crate::outcome::TransportFailure;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use dashmap::DashSet;

/// The registrations one reading got no response for.
#[derive(Debug, Default)]
pub struct SilentRegistrations(DashSet<Identifier>);

impl SilentRegistrations {
    /// Whether `registration` gave the reading no response.
    pub(crate) fn contains(&self, registration: &Identifier) -> bool {
        self.0.contains(registration)
    }

    /// Why a request of the reading for `registration` that ended in `failure` failed. The
    /// first that got no response keeps its reason, and stands for the others that were
    /// under way with it.
    pub(crate) fn failure_of(&self, registration: &Identifier, failure: TransportFailure) -> TransportFailure {
        match failure {
            TransportFailure::TimedOut { .. } | TransportFailure::CoolingDown { .. } | TransportFailure::Undelivered(_) | TransportFailure::Refused(_) => {
                // clone: the reading knows the registration past the request
                if self.0.insert(registration.clone()) {
                    failure
                } else {
                    TransportFailure::PassedOver
                }
            }
            TransportFailure::Unprepared(_)
            | TransportFailure::Unreadable(_)
            | TransportFailure::AnswerRefused(_)
            | TransportFailure::PassedOver
            | TransportFailure::HeldBack
            | TransportFailure::Untold(_) => failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{error::FederationError, outcome::TransportFailure, silent_registrations::SilentRegistrations};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use std::time::Duration;

    #[test]
    fn one_missing_response_stands_for_the_others_of_its_registration_alone() {
        let registration = |name: &str| -> Identifier { format!("urn:csr:{name}").parse().expect("an identifier") };
        let (rooms, halls) = (registration("rooms"), registration("halls"));
        let timed_out = || TransportFailure::TimedOut { after: Duration::from_secs(1) };
        let cooling_down = || TransportFailure::CoolingDown {
            remaining: Duration::from_secs(1),
        };
        let silent = SilentRegistrations::default();
        assert!(matches!(silent.failure_of(&rooms, cooling_down()), TransportFailure::CoolingDown { .. }));
        assert!(matches!(silent.failure_of(&rooms, timed_out()), TransportFailure::PassedOver));
        assert!(silent.contains(&rooms) && !silent.contains(&halls));
        assert!(matches!(silent.failure_of(&halls, timed_out()), TransportFailure::TimedOut { .. }));
    }

    /// The next request may be prepared where one could not be.
    #[test]
    fn a_request_that_was_not_prepared_leaves_its_registration_to_be_asked() {
        let registration: Identifier = "urn:csr:rooms".parse().expect("an identifier");
        let unprepared = || {
            TransportFailure::unprepared(FederationError::LoopDetected {
                registration: registration.clone(),
            })
        };
        let silent = SilentRegistrations::default();
        for _ in 0..2 {
            assert!(matches!(silent.failure_of(&registration, unprepared()), TransportFailure::Unprepared(_)));
        }
        assert!(!silent.contains(&registration));
    }
}
