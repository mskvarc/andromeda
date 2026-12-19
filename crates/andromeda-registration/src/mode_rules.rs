//! The mode-specific admission rules of clauses 5.9.2.4 and 5.9.3.4.
//!
//! The structural rules need only the registration itself: an exclusive
//! registration names one entity by id and at least one attribute (clause
//! 4.3.6.3), and an auxiliary registration advertises consumption operations
//! only. The overlap rules need the store and the local entities: a proxied
//! footprint may collide with another proxied registration or with context data
//! the broker already holds, and clause 5.9.2.4 makes either a `Conflict`.
//!
//! The local Entities and the claims of the other proxied registrations are
//! both read inside the write that would make the new claim, once it runs
//! alone among the writes that may claim and beside no local part of a
//! distributed Entity write. Of two registrations written at once, whichever is
//! written second reads the claim of the first. Of a registration and an Entity
//! write, either the registration reads the Entity or the Entity write's local
//! part finds the claim. Clause 4.3.6.3 asks for that whatever order they
//! arrive in. A creation makes its claim as its write begins; an update makes
//! it once it has read the registration it holds, since the mode the update
//! leaves is known only then.

use crate::{
    error::RegistrationError,
    local_entity_question::{LocalQuestion, local_questions},
    registration_conflict_reason::RegistrationConflictReason,
    registration_validation_reason::RegistrationValidationReason,
    store::{
        entity_presence::EntityPresence,
        registration_claim::RegistrationClaim,
        registration_records::RegistrationRecords,
        registration_write::RegistrationWrite,
    },
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_info::EntityInfo,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode, info::RegistrationInfo, operation::CsrOperation},
    registration_matching::{entity_specification::EntitySpecification, match_specification::RegistrationMatchSpecification},
};
use std::slice;

/// The operations clause 5.9.2.4 admits on an auxiliary registration.
const AUXILIARY_OPERATIONS: [CsrOperation; 3] = [CsrOperation::RetrieveOps, CsrOperation::RetrieveEntity, CsrOperation::QueryEntity];

/// The effective operation set of a registration that names no explicit subset.
///
/// Clause 4.20 makes `federationOps` the default, and Table 5.2.9-1 repeats it.
/// That group reaches well beyond the consumption operations clause 4.3.6.2
/// confines an auxiliary Context Source to, and clause 5.9.2.4 refuses an
/// auxiliary registration whose `operations` leave `retrieveOps`,
/// `retrieveEntity` and `queryEntity`. Handing the general default to an
/// auxiliary registration would therefore make every one of them unregistrable,
/// against clause 4.3.6.2's "Auxiliary Context Source Registrations are always
/// accepted as there can never be a conflict". The default narrows instead to
/// `retrieveOps`, the widest group the auxiliary restriction admits, and a
/// subset of `federationOps`, so nothing outside auxiliary mode moves.
pub(super) const fn default_operations(mode: ForwardingMode) -> [CsrOperation; 1] {
    match mode {
        ForwardingMode::Auxiliary => [CsrOperation::RetrieveOps],
        ForwardingMode::Inclusive | ForwardingMode::Exclusive | ForwardingMode::Redirect => [CsrOperation::FederationOps],
    }
}

/// The mode-dependent shape rules that need nothing beyond the registration.
pub(super) fn validate_structure(mode: ForwardingMode, information: &[RegistrationInfo], operations: &[CsrOperation]) -> Result<(), RegistrationError> {
    match mode {
        ForwardingMode::Exclusive => information.iter().try_for_each(validate_exclusive_entry),
        ForwardingMode::Auxiliary => {
            if operations.iter().all(|operation| AUXILIARY_OPERATIONS.contains(operation)) {
                Ok(())
            } else {
                Err(RegistrationError::Validation(RegistrationValidationReason::AuxiliaryOperationsRestricted))
            }
        }
        ForwardingMode::Inclusive | ForwardingMode::Redirect => Ok(()),
    }
}

/// Clause 4.3.6.3: an exclusive registration relates to specific attributes
/// of a single entity, so every block names entities by id and at least one
/// attribute.
fn validate_exclusive_entry(entry: &RegistrationInfo) -> Result<(), RegistrationError> {
    let selectors = entry
        .entities
        .as_deref()
        .ok_or_else(|| RegistrationError::Validation(RegistrationValidationReason::ExclusiveMissingEntities))?;
    if !selectors.iter().all(EntityInfo::names_one_entity) {
        return Err(RegistrationError::Validation(RegistrationValidationReason::ExclusiveEntityNotById));
    }
    if entry.attribute_names().next().is_none() {
        return Err(RegistrationError::Validation(RegistrationValidationReason::ExclusiveMissingAttributes));
    }
    Ok(())
}

/// The expanded attribute names a block declares, on both axes.
pub(crate) fn declared_attributes(entry: &RegistrationInfo) -> Vec<AttributeName> {
    entry.attribute_names().cloned().collect()
}

/// Whether an existing registration overlaps the footprint `(entity_id,
/// attributes)` (clause 5.12): a block covering the entity that declares one of
/// the attributes, or none at all, since a registration naming no attribute
/// registers the whole entity (clause 4.3.6.3).
fn registration_overlaps(existing: &ContextSourceRegistration, entity_id: &Identifier, attributes: &[AttributeName]) -> bool {
    let entity = EntitySpecification::of_entity(&[], entity_id);
    RegistrationMatchSpecification {
        entities: slice::from_ref(&entity),
        attributes,
    }
    .covers(existing)
}

/// Reject the footprint when another proxied registration in one of
/// `colliding_modes` already claims it, as `write` reads the claims.
async fn reject_overlapping_registrations(
    write: &mut dyn RegistrationWrite,
    self_id: Option<&Identifier>,
    entity_id: &Identifier,
    attributes: &[AttributeName],
    colliding_modes: &[ForwardingMode],
) -> Result<(), RegistrationError> {
    let candidates = write.find_overlapping(Some(entity_id), attributes).await?;
    let collision = candidates.iter().find(|candidate| {
        self_id != Some(&candidate.id)
            && colliding_modes.contains(&candidate.access.mode.unwrap_or_default())
            && registration_overlaps(candidate, entity_id, attributes)
    });
    match collision {
        Some(existing) => Err(RegistrationError::Conflict(RegistrationConflictReason::RegistrationCoversEntity {
            registration: existing.id.clone(),   // clone: the error owns the borrowed candidate identifier.
            entity: Box::new(entity_id.clone()), // clone: the error owns the borrowed request identifier.
        })),
        None => Ok(()),
    }
}

/// The identifiers of the entities `entry` names by id.
pub(crate) fn named_entities(entry: &RegistrationInfo) -> impl Iterator<Item = &Identifier> {
    entry.entities.as_deref().unwrap_or_default().iter().filter_map(|selector| selector.id.as_ref())
}

/// Reject the footprint when a local Entity answers one of `questions`, as
/// `write` reads the Entities (clause 5.9.2.4).
async fn reject_held_footprint(write: &mut dyn RegistrationWrite, questions: Vec<LocalQuestion>) -> Result<(), RegistrationError> {
    for question in questions {
        match write.local_presence(&question.query).await? {
            EntityPresence::Present => return Err(RegistrationError::Conflict(question.refusal)),
            EntityPresence::Absent => {}
        }
    }
    Ok(())
}

/// Reject the footprint of each entity the registration names by id when a
/// registration in one of `colliding_modes` already claims it, as `write`
/// reads the claims.
async fn check_claims(
    write: &mut dyn RegistrationWrite,
    self_id: Option<&Identifier>,
    information: &[RegistrationInfo],
    colliding_modes: &[ForwardingMode],
) -> Result<(), RegistrationError> {
    for entry in information {
        let attributes = declared_attributes(entry);
        for entity_id in named_entities(entry) {
            reject_overlapping_registrations(write, self_id, entity_id, &attributes, colliding_modes).await?;
        }
    }
    Ok(())
}

/// Reject the footprint of a registration in `mode` with `information` when a
/// local Entity answers one of `questions`, then when another proxied
/// registration claims it, both as `write`, which makes the registration's
/// claim, reads them. `self_id` is the registration being updated, which never
/// conflicts with itself.
///
/// An exclusive registration collides with an exclusive or redirect one
/// (clause 5.9.2.4), and a redirect registration with an exclusive one (clause
/// 4.3.6.3). An inclusive or auxiliary registration collides with nothing.
async fn reject_conflicts(
    write: &mut dyn RegistrationWrite,
    questions: Vec<LocalQuestion>,
    mode: ForwardingMode,
    information: &[RegistrationInfo],
    self_id: Option<&Identifier>,
) -> Result<(), RegistrationError> {
    reject_held_footprint(write, questions).await?;
    match mode {
        ForwardingMode::Exclusive => check_claims(write, self_id, information, &[ForwardingMode::Exclusive, ForwardingMode::Redirect]).await,
        ForwardingMode::Redirect => check_claims(write, self_id, information, &[ForwardingMode::Exclusive]).await,
        ForwardingMode::Inclusive | ForwardingMode::Auxiliary => Ok(()),
    }
}

/// Begin the write of a new registration in `mode` with `information`, once
/// its footprint passes the overlap rules, read in the write itself. The
/// registered types are expanded with `engine` before the write begins.
pub(super) async fn begin_conflict_free_write<'store>(
    records: &'store dyn RegistrationRecords,
    engine: &JsonLdEngine,
    mode: ForwardingMode,
    information: &[RegistrationInfo],
) -> Result<Box<dyn RegistrationWrite + 'store>, RegistrationError> {
    let questions = local_questions(engine, mode, information).await?;
    let mut write = records.begin_write(RegistrationClaim::of(mode)).await?;
    reject_conflicts(write.as_mut(), questions, mode, information, None).await?;
    Ok(write)
}

/// Make, in the `write` that holds the registration `id`, the claim the update
/// leaving it in `mode` with `information` makes, once the footprint passes
/// the overlap rules, read in the write itself. The registered types are
/// expanded with `engine` before the claim is made, so the write keeps other
/// claims and local writes waiting no longer than its reads take.
pub(super) async fn claim_conflict_free(
    write: &mut dyn RegistrationWrite,
    engine: &JsonLdEngine,
    mode: ForwardingMode,
    information: &[RegistrationInfo],
    id: &Identifier,
) -> Result<(), RegistrationError> {
    let questions = local_questions(engine, mode, information).await?;
    write.claim(RegistrationClaim::of(mode)).await?;
    reject_conflicts(write, questions, mode, information, Some(id)).await
}

#[cfg(test)]
mod tests {
    use crate::{
        error::RegistrationError,
        fixed_store::{FixedStore, WriteStep, registration},
        mode_rules::{begin_conflict_free_write, claim_conflict_free, default_operations, validate_structure},
        service_fixture::offline_engine,
        store::{
            entity_presence::EntityPresence,
            held_registration::HeldRegistration,
            registration_claim::RegistrationClaim,
            registration_records::RegistrationRecords,
        },
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo, operation::CsrOperation};
    use sonic_rs::json;
    use std::slice;

    /// Whether the write of a registration in `mode` with `information`, an
    /// update of `self_id` when it is one, makes its claim on `store` clear of
    /// conflicts.
    async fn conflict_check(
        store: &FixedStore,
        mode: ForwardingMode,
        information: &[RegistrationInfo],
        self_id: Option<&Identifier>,
    ) -> Result<(), RegistrationError> {
        match self_id {
            None => begin_conflict_free_write(store, &offline_engine(), mode, information).await.map(drop),
            Some(id) => {
                let HeldRegistration { mut write, .. } = store.begin_update(id).await?.expect("the store holds the registration updated");
                claim_conflict_free(write.as_mut(), &offline_engine(), mode, information, id).await
            }
        }
    }

    fn info(value: &sonic_rs::Value) -> RegistrationInfo {
        sonic_rs::from_value(value).expect("valid RegistrationInfo")
    }

    const VEHICLE: &str = "https://example.org/Vehicle";
    const SPEED: &str = "https://example.org/speed";
    const FUEL: &str = "https://example.org/fuel";
    const V1: &str = "urn:ngsi-ld:Vehicle:V1";

    fn exclusive_info(entity_id: &str, attributes: &[&str]) -> sonic_rs::Value {
        json!({"entities": [{"type": VEHICLE, "id": entity_id}], "propertyNames": attributes})
    }

    #[test]
    fn an_exclusive_registration_needs_an_entity_id_and_at_least_one_attribute() {
        let type_only = info(&json!({"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}));
        let pattern = info(&json!({"entities": [{"type": VEHICLE, "idPattern": "urn:.*"}], "propertyNames": [SPEED]}));
        let no_attributes = info(&json!({"entities": [{"type": VEHICLE, "id": V1}]}));
        let attributes_only = info(&json!({"propertyNames": [SPEED]}));
        for entry in [type_only, pattern, no_attributes, attributes_only] {
            assert!(matches!(
                validate_structure(ForwardingMode::Exclusive, &[entry], &[CsrOperation::FederationOps]),
                Err(RegistrationError::Validation(_))
            ));
        }
        let valid = info(&exclusive_info(V1, &[SPEED]));
        assert!(validate_structure(ForwardingMode::Exclusive, &[valid], &[CsrOperation::FederationOps]).is_ok());
    }

    #[test]
    fn an_auxiliary_registration_may_only_advertise_consumption_operations() {
        let entry = info(&json!({"entities": [{"type": VEHICLE}]}));
        assert!(matches!(
            validate_structure(ForwardingMode::Auxiliary, slice::from_ref(&entry), &[CsrOperation::CreateEntity]),
            Err(RegistrationError::Validation(_))
        ));
        assert!(matches!(
            validate_structure(ForwardingMode::Auxiliary, slice::from_ref(&entry), &[CsrOperation::FederationOps]),
            Err(RegistrationError::Validation(_))
        ));
        assert!(validate_structure(ForwardingMode::Auxiliary, &[entry], &[CsrOperation::RetrieveEntity, CsrOperation::QueryEntity]).is_ok());
    }

    #[test]
    fn the_default_operation_set_of_an_auxiliary_registration_survives_its_own_admission_rule() {
        let entry = info(&json!({"entities": [{"type": VEHICLE}]}));
        // Clause 4.3.6.2 promises an auxiliary registration is always accepted;
        // it can only keep that promise if its default set is one clause
        // 5.9.2.4 admits.
        assert_eq!(default_operations(ForwardingMode::Auxiliary), [CsrOperation::RetrieveOps]);
        assert!(validate_structure(ForwardingMode::Auxiliary, &[entry], &default_operations(ForwardingMode::Auxiliary)).is_ok());
    }

    #[test]
    fn every_other_mode_keeps_the_clause_4_20_default_operation_set() {
        for mode in [ForwardingMode::Inclusive, ForwardingMode::Exclusive, ForwardingMode::Redirect] {
            assert_eq!(default_operations(mode), [CsrOperation::FederationOps], "{mode} must default to federationOps");
        }
    }

    #[test]
    fn inclusive_and_redirect_registrations_have_no_structural_mode_rule() {
        let entry = info(&json!({"entities": [{"type": VEHICLE}]}));
        assert!(validate_structure(ForwardingMode::Inclusive, slice::from_ref(&entry), &[CsrOperation::CreateEntity]).is_ok());
        assert!(validate_structure(ForwardingMode::Redirect, &[entry], &[CsrOperation::CreateEntity]).is_ok());
    }

    #[tokio::test]
    async fn an_exclusive_registration_over_an_existing_exclusive_or_redirect_footprint_is_a_conflict() {
        for existing_mode in ["exclusive", "redirect"] {
            let store = FixedStore::new(vec![registration(
                "urn:ngsi-ld:csr:existing",
                existing_mode,
                &json!([exclusive_info(V1, &[SPEED])]),
            )]);
            let result = conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], None).await;
            assert!(matches!(result, Err(RegistrationError::Conflict(_))), "{existing_mode} must conflict");
        }
    }

    #[tokio::test]
    async fn a_disjoint_attribute_or_entity_footprint_does_not_conflict() {
        let store = FixedStore::new(vec![registration(
            "urn:ngsi-ld:csr:existing",
            "exclusive",
            &json!([exclusive_info(V1, &[SPEED])]),
        )]);
        assert!(
            conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[FUEL]))], None)
                .await
                .is_ok()
        );
        assert!(
            conflict_check(
                &store,
                ForwardingMode::Exclusive,
                &[info(&exclusive_info("urn:ngsi-ld:Vehicle:V2", &[SPEED]))],
                None
            )
            .await
            .is_ok()
        );
    }

    #[tokio::test]
    async fn a_redirect_registering_the_whole_entity_overlaps_every_attribute() {
        let whole_entity = registration("urn:ngsi-ld:csr:redirect", "redirect", &json!([{"entities": [{"type": VEHICLE, "id": V1}]}]));
        let store = FixedStore::new(vec![whole_entity]);
        let result = conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[FUEL]))], None).await;
        assert!(matches!(result, Err(RegistrationError::Conflict(_))));
    }

    #[tokio::test]
    async fn an_id_pattern_registration_overlaps_the_ids_it_matches_only() {
        let pattern = registration(
            "urn:ngsi-ld:csr:pattern",
            "redirect",
            &json!([{"entities": [{"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:V.*"}], "propertyNames": [SPEED]}]),
        );
        let store = FixedStore::new(vec![pattern]);
        assert!(matches!(
            conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], None).await,
            Err(RegistrationError::Conflict(_))
        ));
        assert!(
            conflict_check(
                &store,
                ForwardingMode::Exclusive,
                &[info(&exclusive_info("urn:ngsi-ld:Car:C1", &[SPEED]))],
                None
            )
            .await
            .is_ok()
        );
    }

    /// Clause 5.2.8: the registered `id` decides, so a wide `idPattern` beside
    /// it does not widen the footprint the existing registration claims.
    #[tokio::test]
    async fn an_exclusive_footprint_over_a_registration_naming_id_and_pattern_overlaps_by_the_id_only() {
        let id_and_pattern = registration(
            "urn:ngsi-ld:csr:id-and-pattern",
            "redirect",
            &json!([{"entities": [{"type": VEHICLE, "id": V1, "idPattern": "urn:ngsi-ld:Vehicle:.*"}], "propertyNames": [SPEED]}]),
        );
        let store = FixedStore::new(vec![id_and_pattern]);
        assert!(matches!(
            conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], None).await,
            Err(RegistrationError::Conflict(_))
        ));
        assert!(
            conflict_check(
                &store,
                ForwardingMode::Exclusive,
                &[info(&exclusive_info("urn:ngsi-ld:Vehicle:V2", &[SPEED]))],
                None
            )
            .await
            .is_ok()
        );
    }

    #[tokio::test]
    async fn the_registration_being_updated_never_conflicts_with_itself() {
        let self_id: Identifier = "urn:ngsi-ld:csr:self".parse().expect("valid URI");
        let store = FixedStore::new(vec![registration(self_id.as_str(), "exclusive", &json!([exclusive_info(V1, &[SPEED])]))]);
        assert!(
            conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], Some(&self_id))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn an_exclusive_registration_over_a_local_entity_holding_the_attribute_is_a_conflict() {
        let store = FixedStore::new(Vec::new()).answering_presence(EntityPresence::Present);
        let result = conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], None).await;
        assert!(matches!(result, Err(RegistrationError::Conflict(_))));
        pretty_assertions::assert_eq!(store.steps(), [WriteStep::Begun(RegistrationClaim::Proxied), WriteStep::EntitiesAsked]);
    }

    #[tokio::test]
    async fn a_redirect_registration_over_a_matching_local_entity_is_a_conflict() {
        let store = FixedStore::new(Vec::new()).answering_presence(EntityPresence::Present);
        let by_type = info(&json!({"entities": [{"type": VEHICLE}]}));
        assert!(matches!(
            conflict_check(&store, ForwardingMode::Redirect, &[by_type], None).await,
            Err(RegistrationError::Conflict(_))
        ));
        let attributes_only = info(&json!({"propertyNames": [SPEED]}));
        assert!(matches!(
            conflict_check(&store, ForwardingMode::Redirect, &[attributes_only], None).await,
            Err(RegistrationError::Conflict(_))
        ));
        pretty_assertions::assert_eq!(
            store.steps(),
            [
                WriteStep::Begun(RegistrationClaim::Proxied),
                WriteStep::EntitiesAsked,
                WriteStep::Begun(RegistrationClaim::Proxied),
                WriteStep::EntitiesAsked
            ]
        );
    }

    #[tokio::test]
    async fn a_redirect_registration_over_an_exclusive_footprint_is_a_conflict() {
        let store = FixedStore::new(vec![registration(
            "urn:ngsi-ld:csr:exclusive",
            "exclusive",
            &json!([exclusive_info(V1, &[SPEED])]),
        )]);
        let redirect = info(&json!({"entities": [{"type": VEHICLE, "id": V1}]}));
        assert!(matches!(
            conflict_check(&store, ForwardingMode::Redirect, &[redirect], None).await,
            Err(RegistrationError::Conflict(_))
        ));
    }

    #[tokio::test]
    async fn inclusive_and_auxiliary_registrations_consult_neither_store_nor_entities() {
        let store = FixedStore::new(vec![registration(
            "urn:ngsi-ld:csr:existing",
            "exclusive",
            &json!([exclusive_info(V1, &[SPEED])]),
        )])
        .answering_presence(EntityPresence::Present);
        let entry = info(&exclusive_info(V1, &[SPEED]));
        assert!(conflict_check(&store, ForwardingMode::Inclusive, slice::from_ref(&entry), None).await.is_ok());
        assert!(conflict_check(&store, ForwardingMode::Auxiliary, &[entry], None).await.is_ok());
        assert_eq!(store.steps(), [WriteStep::Begun(RegistrationClaim::Additive); 2]);
    }

    /// Clause 4.3.6.3: the local Entities and the claims a proxied registration
    /// is refused for are read inside the write that would make it, which runs
    /// alone among the writes that may claim and beside no local part of a
    /// distributed Entity write, so an Entity or a claim committed before it is
    /// always read.
    #[tokio::test]
    async fn a_proxied_registration_asks_the_entities_and_reads_the_claims_inside_the_write_it_begins() {
        let exclusive = info(&exclusive_info(V1, &[SPEED]));
        let redirect = info(&json!({"entities": [{"type": VEHICLE, "id": V1}]}));
        for (mode, entry) in [(ForwardingMode::Exclusive, exclusive), (ForwardingMode::Redirect, redirect)] {
            let store = FixedStore::new(Vec::new());
            assert!(conflict_check(&store, mode, &[entry], None).await.is_ok(), "{mode}");
            assert_eq!(
                store.steps(),
                [WriteStep::Begun(RegistrationClaim::Proxied), WriteStep::EntitiesAsked, WriteStep::ClaimsRead],
                "{mode}"
            );
        }
    }

    /// Clause 5.9.3.4 applies the mode rules to the registration as updated,
    /// whose mode is known only once the write holding it has read it: the
    /// update makes its claim then, and asks the Entities and reads the claims
    /// only after it.
    #[tokio::test]
    async fn an_update_makes_its_claim_once_it_holds_the_registration_and_before_it_reads_the_entities_and_claims() {
        let self_id: Identifier = "urn:ngsi-ld:csr:self".parse().expect("valid URI");
        let store = FixedStore::new(vec![registration(self_id.as_str(), "inclusive", &json!([exclusive_info(V1, &[SPEED])]))]);
        assert!(
            conflict_check(&store, ForwardingMode::Exclusive, &[info(&exclusive_info(V1, &[SPEED]))], Some(&self_id))
                .await
                .is_ok()
        );
        assert_eq!(
            store.steps(),
            [
                WriteStep::Held,
                WriteStep::Claimed(RegistrationClaim::Proxied),
                WriteStep::EntitiesAsked,
                WriteStep::ClaimsRead
            ]
        );
    }

    #[tokio::test]
    async fn an_update_leaving_an_inclusive_registration_claims_nothing_and_reads_nothing() {
        let self_id: Identifier = "urn:ngsi-ld:csr:self".parse().expect("valid URI");
        let store = FixedStore::new(vec![registration(self_id.as_str(), "exclusive", &json!([exclusive_info(V1, &[SPEED])]))])
            .answering_presence(EntityPresence::Present);
        assert!(
            conflict_check(&store, ForwardingMode::Inclusive, &[info(&exclusive_info(V1, &[SPEED]))], Some(&self_id))
                .await
                .is_ok()
        );
        assert_eq!(store.steps(), [WriteStep::Held, WriteStep::Claimed(RegistrationClaim::Additive)]);
    }

    #[tokio::test]
    async fn a_footprint_a_local_entity_holds_is_refused_before_the_claims_are_read() {
        let exclusive = info(&exclusive_info(V1, &[SPEED]));
        let redirect = info(&json!({"entities": [{"type": VEHICLE, "id": V1}]}));
        for (mode, entry) in [(ForwardingMode::Exclusive, exclusive), (ForwardingMode::Redirect, redirect)] {
            let store = FixedStore::new(Vec::new()).answering_presence(EntityPresence::Present);
            let result = conflict_check(&store, mode, &[entry], None).await;
            assert!(matches!(result, Err(RegistrationError::Conflict(_))), "{mode}: {result:?}");
            assert_eq!(
                store.steps(),
                [WriteStep::Begun(RegistrationClaim::Proxied), WriteStep::EntitiesAsked],
                "{mode}"
            );
        }
    }
}
