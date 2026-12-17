//! An ISO 8601 duration as the `interval` column it is stored in.
//!
//! A duration is held as whole months, whole days and whole microseconds, the
//! three fields of an `interval`. It binds as its normalized text cast to
//! `interval`, which the server reads into the same three fields exactly: the
//! text has whole months and days and at most six fractional digits of a
//! second. A stored `interval` reads back through its three fields.

use andromeda_ngsi_ld_lexicon::duration::{Iso8601Duration, error::Iso8601DurationError};
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType};
use sea_query::{Expr, SimpleExpr};
use sqlx::postgres::types::PgInterval;

/// The `interval` value `duration` is stored as, `NULL` when it is absent.
pub(crate) fn interval_value(duration: Option<&Iso8601Duration>) -> SimpleExpr {
    cast(Expr::val(duration.map(ToString::to_string)), PostgresType::Interval)
}

/// The duration a nullable `interval` column holds.
///
/// # Errors
///
/// [`Iso8601DurationError::Negative`] when a field is below zero, and
/// [`Iso8601DurationError::AtEveryBound`] for the triple the server reads as
/// `infinity`.
pub(crate) fn duration_of(stored: Option<PgInterval>) -> Result<Option<Iso8601Duration>, Iso8601DurationError> {
    stored
        .map(|interval| Iso8601Duration::from_parts(interval.months, interval.days, interval.microseconds))
        .transpose()
}

#[cfg(test)]
mod tests {
    use crate::stored_duration::{duration_of, interval_value};
    use andromeda_ngsi_ld_lexicon::duration::{Iso8601Duration, error::Iso8601DurationError};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::Query;
    use sqlx::postgres::types::PgInterval;

    fn interval(months: i32, days: i32, microseconds: i64) -> PgInterval {
        PgInterval { months, days, microseconds }
    }

    #[test]
    fn a_stored_interval_reads_back_as_its_fields() {
        let read = duration_of(Some(interval(14, 3, 3_600_000_000))).expect("a held interval");
        assert_eq!(read.map(|duration| duration.to_string()), Some("P1Y2M3DT1H".to_owned()));
        assert_eq!(duration_of(Some(interval(0, 0, 0))), Ok(Some(Iso8601Duration::ZERO)));
        assert_eq!(duration_of(None), Ok(None));
    }

    #[test]
    fn a_negative_or_infinite_interval_is_refused() {
        for (months, days, microseconds) in [(-1, 0, 0), (0, -1, 0), (0, 0, -1)] {
            assert_eq!(duration_of(Some(interval(months, days, microseconds))), Err(Iso8601DurationError::Negative));
        }
        assert_eq!(
            duration_of(Some(interval(i32::MAX, i32::MAX, i64::MAX))),
            Err(Iso8601DurationError::AtEveryBound)
        );
    }

    #[test]
    fn a_duration_binds_as_its_normalized_text_cast_to_interval() {
        let duration: Iso8601Duration = "PT0,5H".parse().expect("a duration");
        let statement = Query::select().expr(interval_value(Some(&duration))).expr(interval_value(None)).to_owned();
        assert_statement_snapshot!("interval-value-binds-normalized-text", statement);
    }
}
