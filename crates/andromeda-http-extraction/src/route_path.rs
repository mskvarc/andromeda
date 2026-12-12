//! Route paths under the broker's two API roots, built at compile time by one
//! macro per root.
//!
//! Every route is registered under its absolute path, so each route family
//! names its root through one of these macros and each prefix is spelled once.
//! The NGSI-LD API root is the prefix clause 6.2 places every resource of
//! Table 6.2-1 under. Andromeda's own namespace sits beside it, versioned by
//! its own segment, so the standard tree carries only the resources that table
//! lists.

/// The route path `$tail` under the NGSI-LD API root, as a string literal:
/// `ngsi_ld_path!("/entities/{id}")` is `"/ngsi-ld/v1/entities/{id}"`.
#[macro_export]
macro_rules! ngsi_ld_path {
    ($tail:literal) => {
        ::core::concat!("/ngsi-ld/v1", $tail)
    };
}

/// The route path `$tail` under Andromeda's own API root, which holds the
/// routes no NGSI-LD clause defines: `andromeda_path!("/tenants")` is
/// `"/ngsi-ld/andromeda/v1/tenants"`.
#[macro_export]
macro_rules! andromeda_path {
    ($tail:literal) => {
        ::core::concat!("/ngsi-ld/andromeda/v1", $tail)
    };
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_tail_follows_the_ngsi_ld_api_root() {
        pretty_assertions::assert_eq!(ngsi_ld_path!("/entities/{id}/attrs"), "/ngsi-ld/v1/entities/{id}/attrs");
    }

    #[test]
    fn a_tail_follows_the_andromeda_api_root() {
        pretty_assertions::assert_eq!(andromeda_path!("/tenants/{tenantName}"), "/ngsi-ld/andromeda/v1/tenants/{tenantName}");
    }
}
