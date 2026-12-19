//! The NGSI-LD URN namespace, `urn:ngsi-ld:` (ETSI GS CIM 009 v1.9.1 Annex
//! A.3).
//!
//! Every URN the workspace builds or reads in the namespace is spelled from
//! here. [`ngsi_ld_urn_nid!`](crate::ngsi_ld_urn_nid) expands to the namespace
//! identifier as a literal, for a `concat!` that takes literals only, and the
//! constants are built from it. The NGSI-LD Null holds the one other spelling,
//! because the macro that validates it at compile time reads a literal alone.

/// Expands to the namespace identifier of every NGSI-LD URN, `ngsi-ld`, as a
/// string literal.
///
/// Use it inside a `concat!`, which takes literals only; everywhere else use
/// [`NGSI_LD_URN_NID`] or [`NGSI_LD_URN_PREFIX`].
#[macro_export]
macro_rules! ngsi_ld_urn_nid {
    () => {
        "ngsi-ld"
    };
}

/// The namespace identifier of every NGSI-LD URN, `ngsi-ld` (IETF RFC 8141
/// section 2).
pub const NGSI_LD_URN_NID: &str = crate::ngsi_ld_urn_nid!();

/// The text every NGSI-LD URN begins with, `urn:ngsi-ld:`, which is the `urn`
/// scheme and the namespace identifier, each followed by its `:`.
pub const NGSI_LD_URN_PREFIX: &str = concat!("urn:", crate::ngsi_ld_urn_nid!(), ":");

#[cfg(test)]
mod tests {
    use crate::urn_namespace::{NGSI_LD_URN_NID, NGSI_LD_URN_PREFIX};
    use urn_rs::Urn;

    /// Annex A.3 spells an NGSI-LD URN as `urn:ngsi-ld:` followed by its
    /// namespace-specific string.
    #[test]
    fn the_namespace_is_the_one_annex_a_3_names() {
        pretty_assertions::assert_eq!((NGSI_LD_URN_NID, NGSI_LD_URN_PREFIX), ("ngsi-ld", "urn:ngsi-ld:"));
    }

    #[test]
    fn a_urn_spelled_after_the_prefix_is_in_the_namespace() {
        let urn: Urn = format!("{NGSI_LD_URN_PREFIX}Vehicle:1").parse().expect("a URN");
        pretty_assertions::assert_eq!((urn.nid(), urn.nss()), (NGSI_LD_URN_NID, "Vehicle:1"));
    }
}
