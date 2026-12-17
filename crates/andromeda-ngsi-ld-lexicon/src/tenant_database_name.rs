//! Where one tenant's data lives.

use derive_more::{AsRef, Display, From, Into};
use serde::Serialize;

/// The store-side name of the database backing one tenant.
///
/// Opaque on purpose: the tenancy layer decides which tenant needs a runtime and
/// never what the name means. Whether it is a PostgreSQL database, a keyspace or
/// a prefix is the store's to know, and giving it a type rather than passing a
/// `String` is what stops a tenant name and a database name being
/// interchangeable at a call site. It is serialized as the store spelled it, the
/// form an operator finds the database under.
#[derive(Debug, Clone, PartialEq, Eq, Hash, AsRef, Display, From, Into, Serialize)]
#[as_ref(str)]
#[serde(transparent)]
pub struct TenantDatabaseName(String);

impl TenantDatabaseName {
    /// The name as a string slice, for a store that has to spell it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
