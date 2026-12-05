//! The connection pools one tenant's runtime holds open and closes last.

use andromeda_postgresql_pool::planned_sessions::PlannedSessions;
use sqlx::PgPool;

/// The pools of one tenant's runtime.
pub(crate) struct TenantPools {
    /// The tenant's serving pool, which requests run on.
    pub(crate) serving: PgPool,
    /// The sessions the tenant's statements planned once per connection and
    /// serially run on, beside the serving pool; `None` behind a
    /// transaction-pooling proxy or when the planned session share makes no
    /// whole session.
    pub(crate) planned_sessions: Option<PlannedSessions>,
    /// The one-connection pool the build's reads and the background work run
    /// on, closed last: the teardown's final reads run on it.
    pub(crate) background: PgPool,
}

impl TenantPools {
    /// Close the planned sessions, then the serving pool, then the background
    /// pool, each once the connections in use have come back.
    pub(crate) async fn close(&self) {
        if let Some(sessions) = &self.planned_sessions {
            sessions.close().await;
        }
        self.serving.close().await;
        self.background.close().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_background_pool_closes_after_the_planned_sessions_and_the_serving_pool() -> Result<(), &'static str> {
        let source = include_str!("tenant_pools.rs");
        let planned_close = source.find("sessions.close().await").ok_or("planned sessions close missing")?;
        let serving_close = source.find("self.serving.close().await").ok_or("serving pool close missing")?;
        let background_close = source.find("self.background.close().await").ok_or("background pool close missing")?;
        assert!(planned_close < serving_close);
        assert!(serving_close < background_close, "the background pool closes last");
        Ok(())
    }
}
