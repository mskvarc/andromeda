//! Whether a driver error says the store cannot be reached right now, and
//! whether it says the one connection it came over was lost.

use crate::{
    saturation::{is_connection_resource_exhausted, is_pooler_backpressure},
    sql_state::SqlState,
};
use sqlx::error::DatabaseError;
use std::io::ErrorKind;

/// Whether a [`sqlx::Error`] reports that the store could not be reached, or
/// that the connection to it was lost, rather than a fault of the statement.
///
/// Nothing of the operation is known to have persisted, so it can be sent
/// again once the store is back. Saturation is decided before this, so a
/// pooler's `query_wait_timeout` and the host's socket exhaustion, which share
/// these shapes, are never reported here. The shapes are:
///
/// - a [`sqlx::Error::Database`] whose SQLSTATE says the server is going away
///   or not yet accepting work ([`is_server_going_away`]), or that it ended
///   the session ([`is_session_ended`]);
/// - a [`sqlx::Error::Database`] in SQLSTATE class `08`, a connection
///   exception, which is also what a transaction pooler reports while it cannot
///   log in to the server;
/// - a [`sqlx::Error::Io`] of any kind: the connection was refused, reset or
///   closed under the statement;
/// - [`sqlx::Error::Tls`] and [`sqlx::Error::Protocol`]: the connection could
///   not be established or was cut mid-message;
/// - [`sqlx::Error::PoolClosed`]: the pool is shutting down, so the request
///   belongs on another instance or a retry;
/// - [`sqlx::Error::WorkerCrashed`] and [`sqlx::Error::BeginFailed`]: the
///   connection's worker or its transaction start failed.
#[must_use]
pub fn is_store_unavailable(error: &sqlx::Error) -> bool {
    if let sqlx::Error::Database(database_error) = error {
        let database_error = database_error.as_ref();
        return !is_pooler_backpressure(database_error)
            && (is_server_going_away(database_error) || is_session_ended(database_error) || is_connection_exception(database_error));
    }
    if let sqlx::Error::Io(io_error) = error {
        return !is_connection_resource_exhausted(io_error);
    }
    matches!(
        error,
        sqlx::Error::Tls(_) | sqlx::Error::Protocol(_) | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed | sqlx::Error::BeginFailed
    )
}

/// Whether a [`sqlx::Error`] says the connection it came over was lost, so the
/// operation may succeed when sent again over another connection of the same
/// store.
///
/// Every such error is the store being unavailable ([`is_store_unavailable`]),
/// but only the end of the connection itself counts here, never a fault that
/// would come back on any connection. The shapes are:
///
/// - a [`sqlx::Error::Io`] a dead connection reports: reset, aborted, a broken
///   pipe, the stream ended, not connected, or timed out;
/// - a [`sqlx::Error::Database`] whose SQLSTATE says the server ended the
///   session ([`is_server_going_away`], [`is_session_ended`]), or
///   `connection_failure` (08006), which a proxy reports when its connection
///   to the server dropped.
///
/// A [`sqlx::Error::Protocol`] message the driver could not follow, SQLSTATE
/// 08P01 (`protocol_violation`), which a pooler also reports for its own
/// limits, every other connection exception, a TLS failure, a refused
/// connection and a closed pool are not: each describes the store or the
/// statement rather than the one connection.
#[must_use]
pub fn is_connection_lost(error: &sqlx::Error) -> bool {
    if let sqlx::Error::Database(database_error) = error {
        let database_error = database_error.as_ref();
        return is_server_going_away(database_error)
            || is_session_ended(database_error)
            || SqlState::of_database(database_error) == Some(SqlState::ConnectionFailure);
    }
    if let sqlx::Error::Io(io_error) = error {
        return matches!(
            io_error.kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof
                | ErrorKind::NotConnected
                | ErrorKind::TimedOut
        );
    }
    false
}

/// Whether a database error says the server cannot serve the request right now.
///
/// SQLSTATE 57P01 (`admin_shutdown`: the backend was terminated by an
/// administrator), 57P02 (`crash_shutdown`: another backend crashed and the
/// server is resetting) and 57P03 (`cannot_connect_now`: the server is starting
/// up or shutting down) all describe the server, not the request. The
/// backend's transaction was rolled back with it.
fn is_server_going_away(error: &dyn DatabaseError) -> bool {
    matches!(
        SqlState::of_database(error),
        Some(SqlState::AdminShutdown | SqlState::CrashShutdown | SqlState::CannotConnectNow)
    )
}

/// Whether a database error says the server ended the session it came over.
///
/// SQLSTATE 57P05 (`idle_session_timeout`) ends a session that sat idle past
/// the server's bound. The server sends the error when the timeout fires and
/// closes the session, and the driver reads it at the session's next
/// exchange, before that exchange's statement ran, so nothing of the
/// operation persisted.
fn is_session_ended(error: &dyn DatabaseError) -> bool {
    SqlState::of_database(error) == Some(SqlState::IdleSessionTimeout)
}

/// Whether a database error is in SQLSTATE class `08`, a connection exception.
fn is_connection_exception(error: &dyn DatabaseError) -> bool {
    error.code().is_some_and(|code| code.starts_with("08"))
}

#[cfg(test)]
mod tests {
    use crate::{
        fake_database_error::FakeDatabaseError,
        store_unavailability::{is_connection_lost, is_store_unavailable},
    };
    use std::io::{Error as IoError, ErrorKind};

    /// A database error reporting the given SQLSTATE.
    fn database_error(code: &str) -> sqlx::Error {
        FakeDatabaseError::new("connection failure", code).into_sqlx()
    }

    #[test]
    fn an_administrator_or_crash_shutdown_or_startup_is_the_store_being_unavailable() {
        for code in ["57P01", "57P02", "57P03"] {
            assert!(is_store_unavailable(&database_error(code)), "{code}");
        }
    }

    #[test]
    fn a_session_the_server_ended_for_idling_is_the_store_being_unavailable() {
        assert!(is_store_unavailable(&database_error("57P05")));
    }

    #[test]
    fn every_connection_exception_is_the_store_being_unavailable() {
        for code in ["08000", "08003", "08006", "08001", "08004"] {
            assert!(is_store_unavailable(&database_error(code)), "{code}");
        }
        let login_retry = FakeDatabaseError::new("server login has been failing, try again later (server_login_retry)", "08P01");
        assert!(is_store_unavailable(&login_retry.into_sqlx()));
    }

    #[test]
    fn a_pooler_query_wait_timeout_is_not_unavailability() {
        let wait_timeout = FakeDatabaseError::new("query_wait_timeout", "08P01");
        assert!(!is_store_unavailable(&wait_timeout.into_sqlx()));
    }

    #[test]
    fn a_transport_failure_is_the_store_being_unavailable() {
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
            ErrorKind::UnexpectedEof,
            ErrorKind::NotConnected,
            ErrorKind::TimedOut,
        ] {
            assert!(is_store_unavailable(&sqlx::Error::Io(IoError::from(kind))), "{kind}");
        }
        assert!(is_store_unavailable(&sqlx::Error::PoolClosed));
        assert!(is_store_unavailable(&sqlx::Error::WorkerCrashed));
        assert!(is_store_unavailable(&sqlx::Error::BeginFailed));
    }

    #[test]
    fn local_socket_exhaustion_is_not_unavailability() {
        assert!(!is_store_unavailable(&sqlx::Error::Io(IoError::from(ErrorKind::AddrNotAvailable))));
        assert!(!is_store_unavailable(&sqlx::Error::Io(IoError::from(ErrorKind::AddrInUse))));
    }

    #[test]
    fn a_statement_timeout_or_constraint_is_not_unavailability() {
        for code in ["57014", "23505", "40P01"] {
            assert!(!is_store_unavailable(&database_error(code)), "{code}");
        }
        assert!(!is_store_unavailable(&sqlx::Error::RowNotFound));
    }

    fn lost_connections() -> Vec<sqlx::Error> {
        let dead = [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
            ErrorKind::UnexpectedEof,
            ErrorKind::NotConnected,
            ErrorKind::TimedOut,
        ]
        .map(|kind| sqlx::Error::Io(IoError::from(kind)));
        let ended = ["57P01", "57P02", "57P03", "57P05", "08006"].map(database_error);
        dead.into_iter().chain(ended).collect()
    }

    #[test]
    fn a_dead_socket_or_a_session_the_server_ended_is_a_lost_connection() {
        for error in lost_connections() {
            assert!(is_connection_lost(&error), "{error}");
        }
    }

    #[test]
    fn every_lost_connection_is_the_store_being_unavailable() {
        for error in lost_connections() {
            assert!(is_store_unavailable(&error), "{error}");
        }
    }

    #[test]
    fn a_protocol_fault_is_not_a_lost_connection() {
        assert!(!is_connection_lost(&sqlx::Error::Protocol("unexpected message".to_owned())));
        assert!(!is_connection_lost(&database_error("08P01")));
        assert!(!is_connection_lost(&FakeDatabaseError::new("query_wait_timeout", "08P01").into_sqlx()));
    }

    #[test]
    fn another_connection_exception_or_a_failure_to_connect_is_not_a_lost_connection() {
        for code in ["08000", "08001", "08003", "08004"] {
            assert!(!is_connection_lost(&database_error(code)), "{code}");
        }
        for kind in [ErrorKind::ConnectionRefused, ErrorKind::AddrNotAvailable, ErrorKind::AddrInUse] {
            assert!(!is_connection_lost(&sqlx::Error::Io(IoError::from(kind))), "{kind}");
        }
        assert!(!is_connection_lost(&sqlx::Error::Tls(Box::new(IoError::from(ErrorKind::InvalidData)))));
        assert!(!is_connection_lost(&sqlx::Error::PoolClosed));
        assert!(!is_connection_lost(&sqlx::Error::WorkerCrashed));
        assert!(!is_connection_lost(&sqlx::Error::BeginFailed));
    }

    #[test]
    fn a_statement_failure_is_not_a_lost_connection() {
        for code in ["57014", "23505", "40P01", "42P01"] {
            assert!(!is_connection_lost(&database_error(code)), "{code}");
        }
        assert!(!is_connection_lost(&sqlx::Error::RowNotFound));
    }
}
