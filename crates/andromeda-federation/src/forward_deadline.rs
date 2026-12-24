//! How long a forward waits for the answer of a context source.

use crate::FederationService;
use andromeda_ngsi_ld_lexicon::positive_milliseconds::PositiveMilliseconds;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use std::time::Duration;

/// Which deadline a forward is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardDeadline {
    /// The one its registration declares (`management.timeout`, clause 5.2.34),
    /// or the configured default.
    OfRegistration,
    /// The same, and never later than the configured default: for a sender that
    /// has more to send than this forward.
    AtMostDefault,
}

impl FederationService {
    /// The deadline a forwarded request to `registration` gets: its
    /// `management.timeout` (clause 5.2.34) or the configured default.
    pub(crate) fn timeout_for(&self, registration: &ContextSourceRegistration) -> Duration {
        registration
            .access
            .management
            .as_ref()
            .and_then(|management| management.timeout.as_ref())
            .map_or(self.default_timeout, PositiveMilliseconds::as_duration)
    }

    /// How long a request to `registration` waits for its answer under
    /// `deadline`.
    pub(crate) fn time_given(&self, registration: &ContextSourceRegistration, deadline: ForwardDeadline) -> Duration {
        let declared = self.timeout_for(registration);
        match deadline {
            ForwardDeadline::OfRegistration => declared,
            ForwardDeadline::AtMostDefault => declared.min(self.default_timeout),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{fixed_registration_store::offline_service, forward_deadline::ForwardDeadline};
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::json;
    use std::time::Duration;

    /// A registration whose `management.timeout` is `timeout` milliseconds.
    fn timing_out_after(timeout: u64) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:slow",
            "type": "ContextSourceRegistration",
            "endpoint": "https://source.example.com",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "management": {"timeout": timeout},
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration")
    }

    /// A registration declares any timeout, and a sender with more to send can't
    /// wait for as long as each one asks for.
    #[test]
    fn a_bounded_forward_waits_for_the_shorter_of_the_two_timeouts() {
        let service = offline_service(Vec::new());
        let default = service.default_timeout;
        let short = Duration::from_millis(100);
        for (timeout, deadline, given) in [
            (600_000, ForwardDeadline::OfRegistration, Duration::from_mins(10)),
            (600_000, ForwardDeadline::AtMostDefault, default),
            (100, ForwardDeadline::OfRegistration, short),
            (100, ForwardDeadline::AtMostDefault, short),
        ] {
            pretty_assertions::assert_eq!(service.time_given(&timing_out_after(timeout), deadline), given, "{timeout} ms, {deadline:?}");
        }
    }
}
