//! Whether a fenced commit stores what an exclusive or redirect registration
//! written since its write chose claims (clause 4.3.6.3).
//!
//! A fenced commit holds the claim lock shared, so the exclusive and redirect
//! registrations stand still while it runs and every one committed before is
//! visible to it. When the tenant's registrations changed after the write
//! chose those it is forwarded to, most changes leave its local part as the
//! forwarding left it: an inclusive or auxiliary registration claims nothing,
//! a context source subscription is no registration, and an exclusive or
//! redirect registration of other Entities or other Attributes claims nothing
//! the commit stores. The commit therefore reads the exclusive and redirect
//! registrations that may cover the Entities it stores and lands nothing only
//! when one of them claims what it adds or changes, matched as the write's
//! forwarding matches (clause 5.12).
//!
//! An exclusive registration claims Attributes (clause 5.9.2.4), so it claims
//! what a write gives an Entity of one of its Attributes. A redirect
//! registration claims the Entities it matches, so it claims a created Entity
//! whatever the Entity holds, and an Attribute written to a standing one when
//! it registers that Attribute or none. A write that adds or changes nothing
//! stores nothing a registration could claim. A write that records instances
//! without folding them into current state names no Attributes apart, so any
//! exclusive or redirect registration covering its Entity claims it.

use crate::commit_refusal::context_store;
use andromeda_context_commit::{atomic_write::AtomicWrite, entity_mutation::EntityMutation, error::CommitError, registration_fence::FenceStanding};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, history::written_observation::written_observation};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    registration_matching::{entity_specification::EntitySpecification, match_specification::RegistrationMatchSpecification},
};
use andromeda_postgresql_context_store::csource_registration::proxied_claims::proxied_registrations_on;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use sqlx::PgConnection;
use std::{borrow::Cow, slice::from_ref};

/// What one write stores that a registration may claim.
#[derive(Debug)]
struct StoredFootprint<'write> {
    /// The Entity the write stores.
    entity: &'write Identifier,
    /// The Entity's types (clause 4.5.1).
    types: Cow<'write, [EntityTypeName]>,
    /// What the write stores of it.
    stored: Stored,
}

/// What a write stores of its Entity.
#[derive(Debug)]
enum Stored {
    /// The write brings the Entity into being holding these Attributes.
    Created(Vec<AttributeName>),
    /// The write adds or changes these Attributes of a standing Entity, none
    /// when it changes nothing.
    Changed(Vec<AttributeName>),
    /// The write records instances of the Entity without folding them into
    /// its current state.
    Recorded,
}

impl StoredFootprint<'_> {
    /// What `write` stores, or `None` when it stores nothing of its Entity: a
    /// deletion, or a write that records nothing.
    fn of(write: &AtomicWrite) -> Option<StoredFootprint<'_>> {
        let (types, stored) = match &write.entity {
            EntityMutation::Insert(record) => (Cow::Borrowed(record.projection.types.as_slice()), Stored::Created(names(&record.state))),
            EntityMutation::Update(record) => {
                let changed = match record.replaces.as_deref() {
                    Some(replaced) => written_observation(Some(replaced), &record.state).map_or_else(Vec::new, |observed| names(&observed)),
                    None => names(&record.state),
                };
                (Cow::Borrowed(record.projection.types.as_slice()), Stored::Changed(changed))
            }
            EntityMutation::None if !write.history.is_empty() => (Cow::Owned(write.recorded_entity_types()), Stored::Recorded),
            EntityMutation::None | EntityMutation::Delete => return None,
        };
        Some(StoredFootprint {
            entity: &write.entity_id,
            types,
            stored,
        })
    }

    /// Whether `registration` claims what the write stores.
    fn claimed_by(&self, registration: &ContextSourceRegistration) -> bool {
        let attributes: &[AttributeName] = match (&self.stored, registration.access.mode) {
            (_, Some(ForwardingMode::Inclusive | ForwardingMode::Auxiliary) | None) => return false,
            (Stored::Changed(attributes), Some(ForwardingMode::Exclusive | ForwardingMode::Redirect))
            | (Stored::Created(attributes), Some(ForwardingMode::Exclusive))
                if attributes.is_empty() =>
            {
                return false;
            }
            (Stored::Created(attributes) | Stored::Changed(attributes), Some(ForwardingMode::Exclusive | ForwardingMode::Redirect)) => attributes,
            (Stored::Recorded, Some(ForwardingMode::Exclusive | ForwardingMode::Redirect)) => &[],
        };
        let entity = EntitySpecification::of_entity(&self.types, self.entity);
        RegistrationMatchSpecification {
            entities: from_ref(&entity),
            attributes,
        }
        .covers(registration)
    }
}

/// The names of the Attributes `state` holds.
fn names(state: &EntityState) -> Vec<AttributeName> {
    state.attributes().names().cloned().collect()
}

/// Whether a commit of `footprints` stands while `registrations` are the
/// exclusive and redirect registrations that may cover their Entities.
fn standing(registrations: &[ContextSourceRegistration], footprints: &[StoredFootprint<'_>]) -> FenceStanding {
    if registrations
        .iter()
        .any(|registration| footprints.iter().any(|footprint| footprint.claimed_by(registration)))
    {
        FenceStanding::Overtaken
    } else {
        FenceStanding::Stands
    }
}

/// Whether the commit of `writes`, whose transaction is open on `connection`
/// holding the claim lock shared, stores nothing an exclusive or redirect
/// registration claims, the registrations' names looked up in
/// `attribute_names` on that connection.
///
/// # Errors
///
/// Returns the failure of the registration read.
pub(crate) async fn claim_standing_on(
    connection: &mut PgConnection,
    writes: &[AtomicWrite],
    attribute_names: &dyn NameLookup<AttributeName>,
) -> Result<FenceStanding, CommitError> {
    let footprints: Vec<StoredFootprint<'_>> = writes.iter().filter_map(StoredFootprint::of).collect();
    // clone: the read binds the identifiers as one array it owns
    let ids: Vec<Identifier> = footprints.iter().map(|footprint| footprint.entity.clone()).collect();
    let registrations = proxied_registrations_on(connection, attribute_names, &ids).await.map_err(context_store)?;
    Ok(standing(&registrations, &footprints))
}

#[cfg(test)]
mod tests;
