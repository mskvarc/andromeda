//! The `[federation.forwarding]` table: how requests are forwarded to Context
//! Sources.

use crate::{
    address_rule::AddressRule,
    comma_list::array_or_comma_list,
    human_byte_size::HumanByteSize,
    human_duration::HumanDuration,
    schema::private_addresses::PrivateAddresses,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{num::NonZeroUsize, time::Duration};
use thiserror::Error;

/// How requests are forwarded to Context Sources.
#[derive(Deserialize, Serialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "How requests reach context sources: fan-out, timeouts and the addresses a source may resolve into.")]
pub struct ForwardingConfig {
    /// The most forwarded requests one operation has in flight at once, the
    /// most Linked Entities one level of a join of whole Entities fetches from
    /// context sources at once, and the most queries and retrievals by which
    /// the Linked Entities of a `q` or of a join of split Entities are asked
    /// for at once.
    #[schemars(
        description = "The most forwarded requests one operation has in flight at once. A `join` of whole entities also fetches at most this many linked entities of one level from context sources at once, each through a forwarded retrieval held to the same bound. A `q` that crosses a relationship, and a `join` of split entities, ask for up to 100 linked entities in one query, and for one at a time of a context source that takes no query. At most this many of these queries and retrievals are under way at once, each query held to the same bound over the context sources it goes to."
    )]
    pub max_concurrent: NonZeroUsize,
    /// How long connecting to a Context Source may take, in human-readable
    /// form (`"3s"`).
    #[schemars(description = "How long connecting to a context source may take.")]
    pub connect_timeout: HumanDuration,
    /// How long a forwarded request may take before it is taken to have
    /// failed, unless the registration's `management.timeout` says otherwise
    /// (clause 5.2.34), in human-readable form (`"5s"`).
    #[schemars(
        description = "How long a forwarded request may take before it counts as failed, connecting and reading the answer included. A registration's own `management.timeout` takes precedence."
    )]
    pub request_timeout: HumanDuration,
    /// The largest answer read of a Context Source, in human-readable form
    /// (`"64 MiB"`). A larger one is read no further, and the source counts as
    /// one whose answer cannot be used (clause 6.3.17).
    #[schemars(
        description = "The largest answer the broker reads of a context source. The broker stops reading a larger one and goes on without it: a query is answered from the other sources with an `NGSILD-Warning` that names the registration. A page also holds at most `request_limits.max_json_values` JSON values, and an entity of it at most `request_limits.max_entity_json_values`, as a client's request does. Raise it when a context source answers with larger pages, as an Andromeda broker does whose `request_limits.max_page_body` was raised."
    )]
    pub max_answer_body: HumanByteSize,
    /// The most bytes of Context Source answers held at once, over every request
    /// of every tenant, in human-readable form (`"256 MiB"`). At least
    /// `max_answer_body`.
    #[schemars(
        description = "The most bytes of context source answers the broker holds at once, over every request of every tenant. An answer counts from its first byte until the request that read it is answered. It counts for its bytes, or for 16 bytes for each of its JSON values where that is more. A Snapshot of long histories reads many answers before it stores them, so raise this where one is captured incomplete. An answer that would take the total past this is not read, and the broker goes on without it as it does without one larger than `federation.forwarding.max_answer_body`. The last eighth is kept for answers of at most 64 KiB, as far as `federation.forwarding.max_answer_body` leaves room for it. An answer costs the broker several times its size while it is decoded, so size this to the memory the broker may use."
    )]
    #[schemars(extend("x-andromeda-stability" = "experimental"))]
    pub max_answers_in_flight: HumanByteSize,
    /// Whether a Context Source whose endpoint resolves into private or
    /// reserved address space is `allowed` or `refused`. Checked against the
    /// address actually resolved. Redirects are never followed.
    #[schemars(
        description = "Whether a context source whose endpoint resolves into private or reserved address space is contacted. Checked against the address actually resolved, not the host name. `federation.forwarding.allowed_addresses` exempts addresses from `\"refused\"`, and `federation.forwarding.denied_addresses` refuses addresses whatever this is set to. A redirect from a context source is never followed, whatever this is set to. While this is `\"refused\"` or `federation.forwarding.denied_addresses` lists an address, a request connects to the address the broker resolved and goes through no outbound proxy, the one `HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY` names included, since a proxy resolves the host itself where the check cannot judge the address. Allowed by default because context sources commonly run beside the broker on a private network; set `\"refused\"` when clients you do not trust create registrations."
    )]
    pub private_addresses: PrivateAddresses,
    /// Addresses and subnets a Context Source may resolve into even when
    /// `private_addresses` is `refused`.
    #[serde(deserialize_with = "array_or_comma_list")]
    #[schemars(
        description = "IP addresses and subnets (`\"10.8.0.0/16\"`, `\"10.3.0.17\"`, `\"fd00:1234::/48\"`) that a context source may resolve into even though `federation.forwarding.private_addresses` is `\"refused\"`. Empty by default. An entry in `federation.forwarding.denied_addresses` takes precedence."
    )]
    pub allowed_addresses: Vec<AddressRule>,
    /// Addresses and subnets a Context Source is never contacted at.
    #[serde(deserialize_with = "array_or_comma_list")]
    #[schemars(
        description = "IP addresses and subnets (`\"203.0.113.0/24\"`, `\"198.51.100.9\"`) that a context source must not resolve into, public ones included and whatever `federation.forwarding.private_addresses` is set to. Empty by default. Takes precedence over `federation.forwarding.allowed_addresses`."
    )]
    pub denied_addresses: Vec<AddressRule>,
}

impl Default for ForwardingConfig {
    fn default() -> ForwardingConfig {
        ForwardingConfig {
            max_concurrent: NonZeroUsize::MIN.saturating_add(15),
            connect_timeout: HumanDuration::from_secs(3),
            request_timeout: HumanDuration::from_secs(5),
            max_answer_body: HumanByteSize::mib(64),
            max_answers_in_flight: HumanByteSize::mib(256),
            private_addresses: PrivateAddresses::Allowed,
            allowed_addresses: Vec::new(),
            denied_addresses: Vec::new(),
        }
    }
}

/// A byte ceiling on Context Source answers does not fit the platform's address
/// width.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ForwardingConfigError {
    /// A ceiling beyond the platform address width would admit every answer.
    #[error("federation.forwarding.max_answer_body does not fit the platform address width")]
    MaxAnswerBodyExceedsAddressWidth,
    /// A budget beyond the platform address width would hold every answer.
    #[error("federation.forwarding.max_answers_in_flight does not fit the platform address width")]
    MaxAnswersInFlightExceedsAddressWidth,
}

impl ForwardingConfig {
    /// The largest answer read of a Context Source, in bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ForwardingConfigError::MaxAnswerBodyExceedsAddressWidth`] when
    /// `max_answer_body` does not fit a `usize`.
    pub fn max_answer_body_bytes(&self) -> Result<usize, ForwardingConfigError> {
        usize::try_from(self.max_answer_body.as_u64()).map_err(|_| ForwardingConfigError::MaxAnswerBodyExceedsAddressWidth)
    }

    /// The bytes of answers held at once.
    ///
    /// # Errors
    ///
    /// Returns [`ForwardingConfigError::MaxAnswersInFlightExceedsAddressWidth`]
    /// when `max_answers_in_flight` does not fit a `usize`.
    pub fn max_answers_in_flight_bytes(&self) -> Result<usize, ForwardingConfigError> {
        usize::try_from(self.max_answers_in_flight.as_u64()).map_err(|_| ForwardingConfigError::MaxAnswersInFlightExceedsAddressWidth)
    }

    /// The connection deadline.
    #[must_use]
    pub const fn connect_timeout(&self) -> Duration {
        self.connect_timeout.duration()
    }

    /// The default per-request deadline.
    #[must_use]
    pub const fn request_timeout(&self) -> Duration {
        self.request_timeout.duration()
    }
}
