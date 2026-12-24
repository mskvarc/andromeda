//! Reading what the tables of the distributed subscription side hold of a copy.

use crate::store_fault::undecodable;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use andromeda_subscription_forwarding::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    forwarded_claim::OpenClaim,
    mapping::RecordedCopy,
    redirect_ledger::DebtKey,
};
use chrono::{DateTime, Utc};
use enumset::EnumSet;

/// The remote identifier of a copy, the members its source may hold, the key of
/// its debt, the registration of its claim, the replacement that claim names and
/// since when the source has refused the claimed copy, as the read of one copy
/// returns them.
pub(crate) type CopyRow = (String, Option<Vec<String>>, Option<i64>, Option<String>, Option<String>, Option<DateTime<Utc>>);

/// Parse a stored identifier back into a URI.
pub(crate) fn uri(raw: &str) -> Result<Identifier, SubscriptionForwardingError> {
    raw.parse::<Identifier>()
        .map_err(|error| SubscriptionForwardingError::from(undecodable(&error)))
}

/// The copy the identifiers `(registration, remote)` name.
pub(crate) fn forwarded_copy((registration, remote): &(String, String)) -> Result<ForwardedCopy, SubscriptionForwardingError> {
    Ok(ForwardedCopy {
        registration: uri(registration)?,
        remote_subscription: uri(remote)?,
    })
}

/// The members stored as `names`. A source whose members are not known may hold
/// every one of them.
fn held_members(names: Option<Vec<String>>) -> Result<EnumSet<CopyMember>, SubscriptionForwardingError> {
    match names {
        Some(names) => names
            .iter()
            .map(|name| {
                name.parse::<CopyMember>()
                    .map_err(|error| SubscriptionForwardingError::from(undecodable(&error)))
            })
            .collect(),
        None => Ok(EnumSet::all()),
    }
}

/// The copy one row holds.
pub(crate) fn recorded_copy((remote, held, debt, claimed_at, replacement, refused_since): CopyRow) -> Result<RecordedCopy, SubscriptionForwardingError> {
    Ok(RecordedCopy {
        remote: uri(&remote)?,
        held: held_members(held)?,
        debt: debt.map(DebtKey::from),
        claim: match (claimed_at, replacement) {
            (Some(_), Some(replacement)) => Some(OpenClaim::Replacement(uri(&replacement)?)),
            (Some(_), None) => Some(OpenClaim::Recorded),
            (None, _) => None,
        },
        refused_since,
    })
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::stored_copy::recorded_copy;
    use andromeda_subscription_forwarding::{copy_members::CopyMember, forwarded_claim::OpenClaim};
    use enumset::EnumSet;

    const REMOTE: &str = "urn:ngsi-ld:Subscription:remote";

    /// A copy an earlier release placed names no member, so an update of it
    /// deletes every one the subscription lacks.
    #[test]
    fn a_copy_whose_members_are_not_known_may_hold_every_one() {
        let known = recorded_copy((REMOTE.to_owned(), Some(vec!["q".to_owned(), "expiresAt".to_owned()]), None, None, None, None)).expect("a readable row");
        pretty_assertions::assert_eq!(known.held, CopyMember::Q | CopyMember::ExpiresAt);
        let unknown = recorded_copy((REMOTE.to_owned(), None, None, None, None, None)).expect("a readable row");
        pretty_assertions::assert_eq!(unknown.held, EnumSet::all());
    }

    #[test]
    fn a_claim_is_for_the_recorded_copy_unless_it_names_a_replacement() {
        let claim = |claimed_at: Option<&str>, replacement: Option<&str>| {
            recorded_copy((
                REMOTE.to_owned(),
                None,
                Some(7),
                claimed_at.map(ToOwned::to_owned),
                replacement.map(ToOwned::to_owned),
                None,
            ))
            .expect("a readable row")
            .claim
        };
        let registration = "urn:ngsi-ld:ContextSourceRegistration:b";
        let replacement = "urn:ngsi-ld:Subscription:replacement";
        pretty_assertions::assert_eq!(claim(None, None), None);
        pretty_assertions::assert_eq!(claim(Some(registration), None), Some(OpenClaim::Recorded));
        pretty_assertions::assert_eq!(
            claim(Some(registration), Some(replacement)),
            Some(OpenClaim::Replacement(replacement.parse().expect("a URI")))
        );
    }
}
