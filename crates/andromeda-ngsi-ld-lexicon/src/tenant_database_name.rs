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

#[cfg(test)]
mod tests {
    use crate::tenant_database_name::TenantDatabaseName;

    #[test]
    fn a_database_name_is_spelled_as_the_store_spelled_it() {
        let name = TenantDatabaseName::from(String::from("andromeda_tenant_3f2a"));
        pretty_assertions::assert_eq!(
            (name.as_str(), AsRef::<str>::as_ref(&name), name.to_string()),
            ("andromeda_tenant_3f2a", "andromeda_tenant_3f2a", String::from("andromeda_tenant_3f2a"))
        );
        pretty_assertions::assert_eq!(sonic_rs::to_string(&name).expect("serialises"), "\"andromeda_tenant_3f2a\"");
    }
}
