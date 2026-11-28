//! The part of a tenant's read connections that may be sessions opened with a
//! gated page's planning in force.
//!
//! A gated page planned once per connection without its values, and without
//! parallel workers, answers in a fraction of a millisecond, so opening a
//! transaction to set that planning costs about as much as the page. Reached
//! straight at PostgreSQL, a tenant runs such pages on sessions of its own
//! that open with the planning in force, beside its pool. The share bounds how
//! many of those sessions a tenant opens. The read share admits them with every
//! other read, so they add connections but no concurrent reads, and a page
//! that finds none of them idle sets its planning in a transaction on the pool
//! instead of waiting.

use crate::schema::database::connection_percentage::percent_of;
use derive_more::Into;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A percentage of a tenant's read connections that may be planned sessions,
/// opened beside its pool.
///
/// At most 100: the read share admits no more reads than it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Into, Serialize, Deserialize, JsonSchema)]
#[schemars(
    description = "A percentage of a tenant's read connections, from 0 to 100, that may be sessions opened beside its pool with a page's planning in force."
)]
#[serde(try_from = "u8", into = "u8")]
pub struct PlannedSessionShare(u8);

/// A planned session share past the whole read share.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("a planned session share of {0} percent exceeds the read connections it is a part of; it must be at most 100")]
pub struct PlannedSessionShareError(u8);

impl TryFrom<u8> for PlannedSessionShare {
    type Error = PlannedSessionShareError;

    fn try_from(percent: u8) -> Result<PlannedSessionShare, PlannedSessionShareError> {
        if percent <= PlannedSessionShare::CEILING {
            Ok(PlannedSessionShare(percent))
        } else {
            Err(PlannedSessionShareError(percent))
        }
    }
}

impl PlannedSessionShare {
    /// Half of the read share.
    pub const DEFAULT: PlannedSessionShare = PlannedSessionShare(50);

    /// The largest share, the whole read share.
    pub const CEILING: u8 = 100;

    /// How many planned sessions a tenant whose reads hold `read_connections`
    /// at once may open, rounded down.
    #[must_use]
    pub const fn sessions(self, read_connections: u32) -> u32 {
        percent_of(self.0, read_connections)
    }
}

#[cfg(test)]
mod tests {
    use crate::schema::database::planned_session_share::{PlannedSessionShare, PlannedSessionShareError};
    use pretty_assertions::assert_eq;

    fn share(percent: u8) -> PlannedSessionShare {
        PlannedSessionShare::try_from(percent).expect("a share of at most 100 percent")
    }

    #[test]
    fn the_default_share_opens_half_the_read_connections_rounded_down() {
        assert_eq!(PlannedSessionShare::DEFAULT.sessions(24), 12);
        assert_eq!(PlannedSessionShare::DEFAULT.sessions(3), 1);
        assert_eq!(PlannedSessionShare::DEFAULT.sessions(1), 0);
    }

    #[test]
    fn the_whole_share_opens_every_read_connection_and_none_opens_no_session() {
        assert_eq!(share(100).sessions(24), 24);
        assert_eq!(share(100).sessions(u32::MAX), u32::MAX);
        assert_eq!(share(0).sessions(24), 0);
    }

    #[test]
    fn a_share_past_the_whole_read_share_is_refused() {
        assert_eq!(PlannedSessionShare::try_from(101), Err(PlannedSessionShareError(101)));
        assert_eq!(PlannedSessionShare::try_from(u8::MAX), Err(PlannedSessionShareError(u8::MAX)));
    }

    #[test]
    fn a_share_reads_and_writes_as_its_percentage() {
        assert_eq!(serde_json::from_str::<PlannedSessionShare>("40").ok(), Some(share(40)));
        assert!(serde_json::from_str::<PlannedSessionShare>("101").is_err());
        assert_eq!(serde_json::to_string(&share(40)).ok().as_deref(), Some("40"));
    }
}
