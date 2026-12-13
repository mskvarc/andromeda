//! A tenant a test names for the first time on the durable broker, and what the broker's server holds of it.
//!
//! The broker builds a tenant's database only for a creating request it admits, so after a refused one the server
//! holds neither a database bearing the tenant's name nor a registry row for it, and after an admitted one it holds
//! exactly one of each.

use crate::{broker, broker::BrokerClient, broker_role::BrokerRole, namespace::Namespace, tenant_catalogue::TenantCatalogue};
use googletest::prelude::*;
use ngsi_ld::model::Tenant;

/// A tenant no request has named yet, the client that names it and the catalogue of the server it would live on.
pub struct UnprovisionedTenant {
    /// The test's namespace, which the tenant is named after.
    pub namespace: Namespace,
    /// The tenant.
    pub tenant: Tenant,
    /// The durable broker, every request naming the tenant.
    pub client: BrokerClient,
    /// The tenant registry and database catalogue of the durable broker's server.
    catalogue: TenantCatalogue,
}

impl UnprovisionedTenant {
    /// A tenant of a fresh namespace on the durable broker, of which its server holds no database yet.
    ///
    /// # Errors
    ///
    /// Fails when the stack names no durable broker or server, or the catalogue cannot be read.
    pub async fn fresh() -> Result<UnprovisionedTenant> {
        let namespace = Namespace::fresh();
        let tenant = namespace.tenant()?;
        let client = broker::client(BrokerRole::Durable)?.with_tenant(tenant.clone());
        let catalogue = TenantCatalogue::of(BrokerRole::Durable)?;
        expect_that!(catalogue.databases_labelled(&tenant).await?, eq(0));
        Ok(UnprovisionedTenant {
            namespace,
            tenant,
            client,
            catalogue,
        })
    }

    /// Expects the server to hold no database bearing the tenant's name and the registry no row for it.
    ///
    /// # Errors
    ///
    /// Fails when the catalogue or the registry cannot be read.
    pub async fn expect_unprovisioned(&self) -> Result<()> {
        expect_that!(self.catalogue.databases_labelled(&self.tenant).await?, eq(0));
        expect_that!(self.catalogue.registered_database(&self.tenant).await?, none());
        Ok(())
    }

    /// Expects the server to hold exactly one database bearing the tenant's name, the one the registry row of the
    /// tenant names.
    ///
    /// # Errors
    ///
    /// Fails when the catalogue or the registry cannot be read.
    pub async fn expect_provisioned(&self) -> Result<()> {
        expect_that!(self.catalogue.databases_labelled(&self.tenant).await?, eq(1));
        let database = self.catalogue.registered_database(&self.tenant).await?.or_fail()?;
        expect_that!(self.catalogue.holds(&database).await?, eq(true));
        Ok(())
    }
}
