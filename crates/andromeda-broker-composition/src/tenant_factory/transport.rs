//! Construction of one tenant's notification dispatcher.

use crate::tenant_factory::{assembly_invariant::AssemblyInvariant, error::TenantAssemblyError};
use andromeda_configuration::schema::{link_field_layout::LinkFieldLayout, notifications::delivery::DeliveryConfig};
use andromeda_delivery::dispatch::TransportDispatcher;
use std::sync::Arc;

/// Construct the notification dispatcher for one tenant from its
/// `notifications.delivery` section, laying out the `Link` field lines of
/// every HTTP notification as `link_field` lays out every response.
pub(super) fn construct_dispatcher(delivery: &DeliveryConfig, link_field: LinkFieldLayout) -> Result<Arc<TransportDispatcher>, TenantAssemblyError> {
    let dispatcher = TransportDispatcher::configured(delivery, link_field).map_err(AssemblyInvariant::from)?;
    Ok(Arc::new(dispatcher))
}
