//! The connection pools one tenant's runtime holds open and closes last.

use andromeda_postgresql_pool::planned_sessions::PlannedSessions;
use sqlx::PgPool;

/// The pools of one tenant's runtime.
pub(crate) struct TenantPools {
    /// The tenant's serving pool.
    pub(crate) serving: PgPool,
    /// The sessions the tenant's generic gated statements run on, beside the
    /// serving pool; `None` behind a transaction-pooling proxy or when the
    /// planned session share makes no whole session.
    pub(crate) planned_sessions: Option<PlannedSessions>,
}

impl TenantPools {
    /// Close the planned sessions, then the serving pool, each once the
    /// connections in use have come back.
    pub(crate) async fn close(&self) {
        if let Some(sessions) = &self.planned_sessions {
            sessions.close().await;
        }
        self.serving.close().await;
    }
}
