//! The identifier this broker mints for a subscription it hands to a peer, and
//! how it is told from one the peer assigned.

use crate::{error::SubscriptionForwardingError, forwarding_invariant::ForwardingInvariant};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::SubscriptionId};

/// Who chose the identifier a copy carries at its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdentifierOrigin {
    /// This broker minted it around a random UUID, so no source holds another
    /// subscription under it.
    Minted,
    /// The source assigned it in its answer to the creation (clause 5.2.12). It
    /// means nothing at any other source, which may hold a subscription of its own
    /// under it.
    Assigned,
}

impl IdentifierOrigin {
    /// Who chose `remote`.
    pub(crate) fn of(remote: &Identifier) -> IdentifierOrigin {
        if remote.as_str().starts_with(&SubscriptionId::forwarded_prefix()) {
            IdentifierOrigin::Minted
        } else {
            IdentifierOrigin::Assigned
        }
    }
}

/// Mint an identifier for a subscription this broker hands to a peer: a
/// companion or a forwarded copy, `urn:ngsi-ld:Subscription:forwarded-<uuid>`.
/// Clause 5.2.12 lets the creator choose the identifier. The broker routes a
/// peer's notifications back by its route and mapping records, keyed by the
/// whole identifier, never by parsing the `forwarded-` marker, which tells a
/// human reading the peer's subscription list where the copy came from.
///
/// # Errors
///
/// Returns [`ForwardingInvariant::MintedSubscriptionId`] when the minted
/// identifier does not parse back, which a hyphenated UUID under the
/// `Subscription` kind never fails to do.
pub(crate) fn mint_subscription_id() -> Result<Identifier, SubscriptionForwardingError> {
    SubscriptionId::mint_forwarded()
        .map(Identifier::from)
        .map_err(|error| ForwardingInvariant::MintedSubscriptionId(error).into())
}

#[cfg(test)]
mod tests {
    use crate::minted_subscription_id::{IdentifierOrigin, mint_subscription_id};

    #[test]
    fn a_minted_identifier_is_told_from_one_a_source_assigned() {
        let minted = mint_subscription_id().expect("an identifier is minted");
        pretty_assertions::assert_eq!(IdentifierOrigin::of(&minted), IdentifierOrigin::Minted);
        for assigned in ["urn:ngsi-ld:Subscription:1", "https://example.org/subscriptions/forwarded-1"] {
            pretty_assertions::assert_eq!(
                IdentifierOrigin::of(&assigned.parse().expect("a URI")),
                IdentifierOrigin::Assigned,
                "{assigned}"
            );
        }
    }
}
