//! Turning a matching entity this broker holds in a form it no longer reads
//! into a response warning.
//!
//! Such an entity is left out of the page rather than failing it, so the
//! client learns that the body is incomplete only from a warning. Clause
//! 6.3.17 gives the `NGSILD-Warning` header that role for a page a context
//! source left incomplete, and this is the same condition on the broker's own
//! store: an entity that matched is missing from the body. The warn-code is
//! 299, the IANA code for a warning that persists (RFC 7234 section 5.5.7),
//! because the entity reads no better on the next request.
//!
//! A context source may hold another part of such an entity, which is then in
//! the body, and what is missing from it is the part stored here alone.

use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use thiserror::Error;

/// What a page is missing of a matching entity whose stored rows no longer
/// read back.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum UnreadableEntity {
    /// The entity itself.
    #[error("the stored entity {0} does not read back and is left out of the response")]
    LeftOut(Identifier),
    /// The part stored here of an entity the page answers from its other parts.
    #[error("the part of the entity {0} stored here does not read back and is left out of the response, which holds the parts of its context sources")]
    PartLeftOut(Identifier),
}

/// Append one warning for each entity of `unreadable`, keeping the warnings
/// already gathered.
#[must_use]
pub fn with_unreadable_entity_warnings(mut warnings: Vec<NgsiLdWarning>, unreadable: impl IntoIterator<Item = UnreadableEntity>) -> Vec<NgsiLdWarning> {
    warnings.extend(
        unreadable
            .into_iter()
            .map(|missing| NgsiLdWarning::new(WarnCode::MiscellaneousPersistentWarning, missing)),
    );
    warnings
}

#[cfg(test)]
mod tests {
    use crate::unreadable_entity_warning::{UnreadableEntity, with_unreadable_entity_warnings};
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;

    #[test]
    fn each_unreadable_entity_is_named_by_a_persistent_warning_after_those_already_gathered() {
        let earlier = NgsiLdWarning::new(WarnCode::MiscellaneousWarning, "context source s1 did not respond");
        let building = |number: u32| -> Identifier { format!("urn:ngsi-ld:Building:{number}").parse().expect("valid URI") };
        let warnings = with_unreadable_entity_warnings(
            vec![earlier.clone()],
            [UnreadableEntity::LeftOut(building(7)), UnreadableEntity::PartLeftOut(building(8))],
        );
        assert_eq!(
            warnings,
            vec![
                earlier,
                NgsiLdWarning::new(
                    WarnCode::MiscellaneousPersistentWarning,
                    "the stored entity urn:ngsi-ld:Building:7 does not read back and is left out of the response"
                ),
                NgsiLdWarning::new(
                    WarnCode::MiscellaneousPersistentWarning,
                    "the part of the entity urn:ngsi-ld:Building:8 stored here does not read back and is left out of the response, which holds the parts of its context sources"
                ),
            ]
        );
    }

    #[test]
    fn a_page_without_unreadable_entities_keeps_its_warnings_unchanged() {
        assert_eq!(with_unreadable_entity_warnings(Vec::new(), []), Vec::<NgsiLdWarning>::new());
    }
}
