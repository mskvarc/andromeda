//! Holding a commit to the registrations the forwarding of its distributed
//! write chose (clause 4.3.6.3).
//!
//! A fenced commit begins holding the tenant's claim lock beside the other
//! local parts, in the message that carries its `BEGIN`, so no registration
//! write that may claim commits while it runs, and every one that committed
//! before is visible to its statements. It then checks its fence. A write
//! chosen while the tenant held no registration asks the registration census,
//! which counts a registration before its write can commit, so no statement is
//! spent where the tenant holds none. A write chosen at a change revision
//! reads the change clock's committed revision, which every registration
//! write advances as it commits. When the registrations stand as the write
//! chose them, the commit goes on. When they changed, it reads the exclusive
//! and redirect registrations that may cover what it stores, and writes
//! nothing only when one of them claims part of it: the write is then answered
//! as contended, to be sent again and choose again.

use crate::{claim_standing::claim_standing_on, commit_refusal::context_store};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    error::CommitError,
    registration_fence::{FenceStanding, RegistrationFence},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;
use andromeda_postgresql_context_store::{context_source_change_clock::committed_revision_on, csource_registration::claim_lock::local_part_start};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_seaquery::transaction::TransactionStart;
use andromeda_registration::registration_census::RegistrationCensus;
use sqlx::PgConnection;

/// How a commit under `fence` begins: as `start` says, holding the claim lock
/// beside the other local parts when the fence orders it against the claims.
pub(crate) fn commit_start(start: &TransactionStart, fence: RegistrationFence) -> TransactionStart {
    local_part_start(start.clone(), fence.orders_claims())
}

/// What deciding whether a fence stands takes, once the commit holds the
/// claim lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FenceCheck {
    /// The fence stands without a statement.
    Stands,
    /// The fence stands while the committed change revision is still this
    /// one, and otherwise while no registration claims what the commit stores.
    ReadsRevision(CsourceChangeRevision),
    /// The registrations changed since the write chose them, so the fence
    /// stands while none claims what the commit stores.
    ReadsClaims,
}

/// What deciding whether `fence` stands takes, asking `census` for a write
/// chosen while the tenant held no registration.
pub(crate) fn fence_check(fence: RegistrationFence, census: &RegistrationCensus) -> FenceCheck {
    match fence {
        RegistrationFence::Unfenced => FenceCheck::Stands,
        RegistrationFence::NoneHeld => {
            if census.holds_none() {
                FenceCheck::Stands
            } else {
                FenceCheck::ReadsClaims
            }
        }
        RegistrationFence::AtRevision(chosen_at) => FenceCheck::ReadsRevision(chosen_at),
    }
}

/// Whether `fence` stands for the commit of `writes` whose transaction, begun
/// as [`commit_start`] says, is open on `connection`, asking `census` for a
/// write chosen while the tenant held no registration and looking up the
/// names of the registrations read in `attribute_names` on that connection.
///
/// # Errors
///
/// Returns the failure of the revision read or of the registration read.
pub(crate) async fn fence_standing(
    connection: &mut PgConnection,
    fence: RegistrationFence,
    census: &RegistrationCensus,
    writes: &[AtomicWrite],
    attribute_names: &dyn NameLookup<AttributeName>,
) -> Result<FenceStanding, CommitError> {
    match fence_check(fence, census) {
        FenceCheck::Stands => Ok(FenceStanding::Stands),
        FenceCheck::ReadsRevision(chosen_at) => {
            let committed = committed_revision_on(connection).await.map_err(|error| context_store(error))?;
            if committed == chosen_at {
                Ok(FenceStanding::Stands)
            } else {
                claim_standing_on(connection, writes, attribute_names).await
            }
        }
        FenceCheck::ReadsClaims => claim_standing_on(connection, writes, attribute_names).await,
    }
}

#[cfg(test)]
mod tests {
    use crate::registration_fence_check::{FenceCheck, commit_start, fence_check};
    use andromeda_context_commit::registration_fence::RegistrationFence;
    use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;
    use andromeda_postgresql_seaquery::transaction::TransactionStart;
    use andromeda_registration::registration_census::RegistrationCensus;
    use pretty_assertions::assert_eq;

    fn revision(value: i64) -> CsourceChangeRevision {
        CsourceChangeRevision::from(value)
    }

    #[test]
    fn an_unfenced_commit_begins_plainly_and_always_stands() {
        assert_eq!(
            commit_start(&TransactionStart::default(), RegistrationFence::Unfenced),
            TransactionStart::default()
        );
        assert_eq!(fence_check(RegistrationFence::Unfenced, &RegistrationCensus::new(3)), FenceCheck::Stands);
    }

    #[test]
    fn a_fenced_commit_begins_holding_the_claim_lock() {
        for fence in [RegistrationFence::NoneHeld, RegistrationFence::AtRevision(revision(2))] {
            assert_ne!(commit_start(&TransactionStart::default(), fence), TransactionStart::default(), "{fence:?}");
        }
    }

    /// A registration is counted before its write can commit, so a census
    /// that counts one means a registration the write did not choose may
    /// claim part of it (clause 4.3.6.3), which only the claims decide.
    #[test]
    fn a_write_chosen_in_a_tenant_holding_none_reads_the_claims_once_the_census_counts_one() {
        assert_eq!(fence_check(RegistrationFence::NoneHeld, &RegistrationCensus::new(0)), FenceCheck::Stands);
        assert_eq!(fence_check(RegistrationFence::NoneHeld, &RegistrationCensus::new(1)), FenceCheck::ReadsClaims);
    }

    #[test]
    fn a_write_chosen_at_a_revision_reads_the_revision() {
        assert_eq!(
            fence_check(RegistrationFence::AtRevision(revision(4)), &RegistrationCensus::new(1)),
            FenceCheck::ReadsRevision(revision(4))
        );
    }
}
