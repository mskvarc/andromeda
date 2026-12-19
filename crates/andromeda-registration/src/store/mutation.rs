//! Whether a mutation reached the registration it named.

use crate::error::RegistrationError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// Outcome of a mutation against one registration identifier, carrying what
/// the applied mutation reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationMutation<T> {
    /// One registration was changed, and the store reports this about it.
    Applied(T),
    /// No registration matched the identifier.
    Missing,
}

impl<T> RegistrationMutation<T> {
    /// Require a mutation to have changed the requested registration,
    /// returning what the store reported about the change.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationError::NotFound`] when the mutation matched no
    /// registration carrying `identifier`.
    pub fn require_applied(self, identifier: &Identifier) -> Result<T, RegistrationError> {
        match self {
            RegistrationMutation::Applied(applied) => Ok(applied),
            RegistrationMutation::Missing => Err(RegistrationError::not_found(identifier)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{error::RegistrationError, store::mutation::RegistrationMutation};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;
    use pretty_assertions::assert_eq;

    /// Parse the fixed valid registration identifier used by mutation tests.
    fn registration_identifier() -> Option<Identifier> {
        let parsed = "urn:ngsi-ld:ContextSourceRegistration:test".parse();
        assert!(parsed.is_ok());
        parsed.ok()
    }

    /// An applied store mutation is accepted by registration policy, which
    /// keeps the revision the write drew.
    #[test]
    fn applied_mutation_satisfies_the_registration_precondition() {
        let Some(identifier) = registration_identifier() else {
            return;
        };
        let revision = CsourceChangeRevision::from(3);
        assert_eq!(RegistrationMutation::Applied(revision).require_applied(&identifier).ok(), Some(revision));
    }

    /// A missing store mutation becomes the policy-owned not-found error.
    #[test]
    fn missing_mutation_becomes_registration_not_found() {
        let Some(identifier) = registration_identifier() else {
            return;
        };
        let result = RegistrationMutation::<CsourceChangeRevision>::Missing.require_applied(&identifier);
        assert!(matches!(result, Err(RegistrationError::NotFound { identifier: missing }) if missing == identifier));
    }
}
