//! Appending attributes to an entity (clause 5.6.3).

use crate::{
    EntityService,
    admitted_write::AdmittedEntity,
    error::EntityError,
    read_modify_write::ComputedLanding,
    write_kind::AppendAttributes,
    write_target::WriteTarget,
    written_members::{member_attribute_names, written_member_names},
};
use andromeda_context_commit::{history_record::mutation_history, registration_fence::RegistrationFence};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::{entity_state::EntityState, operation::selection::OverwritePolicy};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use std::sync::Arc;

impl EntityService {
    /// Append the attributes of the admitted Entity Fragment to an existing
    /// entity (clause 5.6.3).
    ///
    /// Clause 5.6.3.4 folds the fragment's `scope` into the target's; it is not
    /// one of the partial update or merge fragments clause 5.5.4 excepts from
    /// its first-level NGSI-LD Null prohibition, so the fragment was admitted
    /// without a deletion sentinel.
    ///
    /// Returns `(requested, not_appended)`, both by expanded name:
    /// - every member the fragment wrote
    /// - the members that were NOT appended, because `noOverwrite` was set
    ///   and the instance already existed
    ///
    /// The append is computed from a state read outside the writing
    /// transaction, so the write states the `modifiedAt` it assumed and is
    /// recomputed against a fresh read if a concurrent writer got in first.
    ///
    /// The write commits only while the registrations stand as `fence` says
    /// its forwarding chose them; when one changed since, nothing lands and
    /// the write is answered as [`EntityError::TransactionContended`] (clause
    /// 4.3.6.3).
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Validation`] when an attribute instance cannot be
    /// appended to the stored ones, [`EntityError::NotFound`] when no entity
    /// carries the identifier of `entity` or the type selector of `entity`
    /// excludes it (clause 5.6.3.4), [`EntityError::Contention`] when concurrent writers
    /// superseded the computed write on every attempt, and
    /// [`EntityError::Persistence`] when the store could not apply it.
    pub async fn append_attrs(
        &self,
        target: &ContextTarget,
        entity: WriteTarget<'_>,
        admitted: AdmittedEntity<AppendAttributes>,
        overwrite: OverwritePolicy,
        fence: RegistrationFence,
    ) -> Result<(Vec<AttributeName>, Vec<AttributeName>), EntityError> {
        let id = entity.id;
        let fragment = admitted.into_document();

        // Clause 5.6.3.5 reports "the list of Attributes actually appended", so
        // the reported set starts from the fragment's own members. Reading it
        // from the merged entity instead would report every attribute the entity
        // already held as if this request had appended it.
        let requested = written_member_names(&fragment)?;
        let ComputedLanding {
            value: (not_appended, events),
            committed_at,
        } = self
            .commit_computed_write(target, entity, fence, |read, now| {
                let previous = &read.state;
                let mut appended = EntityState::clone(previous);
                let not_appended = member_attribute_names(appended.append_attributes(&fragment, overwrite)?)?;
                // Clause 4.8: a touched instance takes `now` for modifiedAt and keeps
                // its createdAt across the read-modify-write.
                appended.settle(Some(previous), now);
                let appended = Arc::new(appended);
                let history = mutation_history(previous, &appended);
                let (write, events) = self.write_if_modified(target, id, read, appended, history, now)?;
                Ok((write, (not_appended, events)))
            })
            .await?;

        if let Some(committed_at) = committed_at {
            self.notifier.publish(target, committed_at, events).await;
        }

        Ok((requested, not_appended))
    }
}
