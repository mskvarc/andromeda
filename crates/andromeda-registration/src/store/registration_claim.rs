//! What a registration write may claim, which decides whether it runs alone
//! among the tenant's other registration writes.
//!
//! Clause 4.3.6.3 lets no two proxied registrations hold the same Attributes
//! of an Entity, and clauses 5.9.2.4 and 5.9.3.4 refuse the second one with a
//! `Conflict`. A conflict check refuses a claim only once it reads it, so a
//! write that may claim runs alone among the tenant's other such writes from
//! before its check until it ends, and reads every claim the writes before it
//! committed. An additive registration claims nothing another registration is
//! refused for (clause 4.3.6.2), so its write runs beside any other.

use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;

/// What a registration write may claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationClaim {
    /// An exclusive or redirect registration, which claims the Entities and
    /// Attributes it registers against every other proxied registration
    /// (clause 4.3.6.3).
    Proxied,
    /// An inclusive or auxiliary registration, which claims nothing another
    /// registration is refused for (clause 4.3.6.2).
    Additive,
}

impl RegistrationClaim {
    /// What a registration forwarding in `mode` claims.
    #[must_use]
    pub const fn of(mode: ForwardingMode) -> RegistrationClaim {
        match mode {
            ForwardingMode::Exclusive | ForwardingMode::Redirect => RegistrationClaim::Proxied,
            ForwardingMode::Inclusive | ForwardingMode::Auxiliary => RegistrationClaim::Additive,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::store::registration_claim::RegistrationClaim;
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use pretty_assertions::assert_eq;

    /// Clause 4.3.6.2 makes inclusive and auxiliary registrations additive,
    /// clause 4.3.6.3 makes exclusive and redirect ones proxied.
    #[test]
    fn exclusive_and_redirect_registrations_claim_and_inclusive_and_auxiliary_ones_add() {
        assert_eq!(
            [
                ForwardingMode::Exclusive,
                ForwardingMode::Redirect,
                ForwardingMode::Inclusive,
                ForwardingMode::Auxiliary
            ]
            .map(RegistrationClaim::of),
            [
                RegistrationClaim::Proxied,
                RegistrationClaim::Proxied,
                RegistrationClaim::Additive,
                RegistrationClaim::Additive
            ]
        );
    }
}
