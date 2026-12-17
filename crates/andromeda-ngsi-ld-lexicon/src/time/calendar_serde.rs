//! Writing a `NaiveTime` member through `#[serde(serialize_with = …)]`.
//!
//! A member typed as a time of day is written as the NGSI-LD `Time` it names
//! spells it (clause 4.6.3), so a serde model holding a bare `chrono` value
//! follows the same rules as every other path. `chrono`'s own
//! serde support is not enabled anywhere in the workspace, so a member that
//! names no adapter does not compile.

/// A time of day.
pub mod time_of_day {
    use crate::time::time_of_day::NgsiLdTime;
    use chrono::NaiveTime;
    use serde::{Serialize, Serializer};

    /// Write the time of day as the clause 4.6.3 `Time` spells it at the
    /// microsecond, `HH:MM:SS.ffffffZ`.
    ///
    /// # Errors
    ///
    /// Propagates whatever the serializer reports.
    pub fn serialize<S>(time: &NaiveTime, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        NgsiLdTime::normalise(*time).serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveTime;
    use serde::Serialize;

    #[derive(Serialize)]
    struct Calendar {
        #[serde(serialize_with = "crate::time::calendar_serde::time_of_day::serialize")]
        at: NaiveTime,
    }

    #[test]
    fn a_time_of_day_is_written_with_six_fractional_digits() {
        for (at, written) in [
            (NaiveTime::from_hms_micro_opt(12, 30, 0, 750_000), r#"{"at":"12:30:00.750000Z"}"#),
            (NaiveTime::from_hms_nano_opt(12, 30, 0, 123_456_789), r#"{"at":"12:30:00.123456Z"}"#),
        ] {
            let calendar = Calendar {
                at: at.expect("a time of day"),
            };
            pretty_assertions::assert_eq!(sonic_rs::to_string(&calendar).expect("serializable"), written);
        }
    }
}
