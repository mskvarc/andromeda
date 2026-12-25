//! What tells one Context Source from another among registrations.

use crate::forwarding_url::forwarding_url;
use andromeda_ngsi_ld_lexicon::tenant::TenantName;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use url::Url;

/// The source a registration leads to: the root its requests go to, and the tenant it is
/// asked as. Two registrations of one source have equal keys, whether or not their
/// endpoints are written with the API base.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SourceKey<'a> {
    /// The root every resource path of the source hangs below.
    root: Url,
    /// The tenant, `None` for the default one.
    tenant: Option<&'a TenantName>,
}

impl<'a> SourceKey<'a> {
    /// The source `registration` leads to. An endpoint no request can be built for leads
    /// nowhere, and is told from others by its own spelling.
    pub(crate) fn of(registration: &'a ContextSourceRegistration) -> SourceKey<'a> {
        let endpoint = registration.access.endpoint.url();
        SourceKey {
            root: forwarding_url(endpoint, &[], None).unwrap_or_else(|_| endpoint.clone()),
            tenant: registration.tenant.as_ref(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::source_key::SourceKey;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::json;

    fn registration(endpoint: &str, tenant: &str) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": endpoint,
            "tenant": tenant,
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration")
    }

    #[test]
    fn a_source_is_told_by_the_root_and_the_tenant_it_is_asked_at() {
        let known = registration("http://broker-b:1026", "fleet");
        for (endpoint, tenant, is_the_same) in [
            ("http://broker-b:1026/", "fleet", true),
            ("http://broker-b:1026/ngsi-ld/v1", "fleet", true),
            ("http://broker-b:1026/ngsi-ld/v1/", "fleet", true),
            ("http://broker-b:1026", "depot", false),
            ("http://broker-b:1027", "fleet", false),
            ("http://broker-b:1026/b", "fleet", false),
        ] {
            let other = registration(endpoint, tenant);
            pretty_assertions::assert_eq!(SourceKey::of(&known) == SourceKey::of(&other), is_the_same, "{endpoint} {tenant}");
        }
    }
}
