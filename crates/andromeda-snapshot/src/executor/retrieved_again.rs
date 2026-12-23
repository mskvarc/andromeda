//! Settling an entity several queries of a Snapshot retrieved (clauses 4.5.5,
//! 4.16, 4.18 and 5.16.1.4).
//!
//! Clause 5.16.1.4 stores the Entity information every query retrieved, and the
//! queries of a Snapshot can retrieve one entity more than once: different
//! Attributes or datasets of it, what different sources hold of it, or the same
//! instance before and after a client changed it. What the branch holds of the
//! entity and what the later query retrieved are then two versions of it. They
//! merge as the versions of several holders do, so the branch holds what one
//! query for all of it would have answered: every Attribute instance either has,
//! the more current of two with one `datasetId`, every type and every Scope.

use crate::{
    error::{Recurrence, SnapshotError, entity_recurrence},
    executor::{
        SnapshotExecutor,
        captured_page::CapturedEntity,
        execution_failure::ExecutionFailure,
        materialized_entities::MaterializedEntities,
        page_outcome::PageOutcome,
        status::failure_detail,
    },
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    operation::{transient_versions::differentiate_transient_versions, version_merge::MergePolicy},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use std::sync::Arc;

impl SnapshotExecutor {
    /// What is written of `retrieved`, entities of one page that `materialized`
    /// says an earlier query stored in `branch`: each merged with what the branch
    /// holds of it, and none of those the page adds nothing to. The branch is read
    /// once for all of them, and not at all without any.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure reading the branch met.
    pub(super) async fn settle_with_branch(
        &self,
        branch: &SnapshotTarget,
        retrieved: Vec<CapturedEntity>,
        materialized: &MaterializedEntities,
    ) -> Result<PageOutcome<CapturedEntity>, SnapshotError> {
        if retrieved.is_empty() {
            return Ok(PageOutcome::Entities(retrieved));
        }
        // clone: the read takes the identifiers the states keep
        let entity_ids: Vec<Identifier> = retrieved.iter().map(|entity| entity.state.id().clone()).collect();
        // clone: a read is addressed to any branch by the same target
        let mut held = match self
            .held_entities
            .get_snapshot_batch(&ContextTarget::Snapshot(branch.clone()), &entity_ids)
            .await
        {
            Ok(held) => held,
            Err(error) => {
                return match entity_recurrence(&error) {
                    Recurrence::Transient => Err(SnapshotError::from(error)),
                    Recurrence::Persistent => Ok(PageOutcome::Ended(failure_detail(
                        ExecutionFailure::ReadHeldEntities { cause: &error }.problem(),
                    ))),
                };
            }
        };
        let at = Utc::now();
        let settled = retrieved
            .into_iter()
            .filter_map(|entity| match held.remove(entity.state.id()) {
                Some(stored) => settled(stored.state, entity, materialized, at),
                None => Some(entity),
            })
            .collect();
        Ok(PageOutcome::Entities(settled))
    }
}

/// The entity both `held`, the state the branch holds, and `retrieved` are
/// versions of, as it stands at `at`; `None` where `retrieved` adds nothing to
/// what the branch holds.
///
/// The transience of either version moves onto its own Attributes before the
/// two are folded (clause 4.5.5.2), and an instance past its `expiresAt` is
/// discarded before it can stand over a valid one (clause 4.5.5.3).
fn settled(held: Arc<EntityState>, retrieved: CapturedEntity, materialized: &MaterializedEntities, at: DateTime<Utc>) -> Option<CapturedEntity> {
    let answered = materialized.times_of(held.id());
    let system_times = answered.spanning(retrieved.system_times);
    let mut merged = EntityState::clone(&held);
    let mut later = Arc::unwrap_or_clone(retrieved.state);
    differentiate_transient_versions([&mut merged, &mut later]);
    merged.remove_expired_instances(at);
    merged.merge_version(later, MergePolicy::Instances);
    (system_times != answered || merged != *held).then(|| CapturedEntity {
        state: Arc::new(merged),
        system_times,
        replaces: Some(held),
    })
}

#[cfg(test)]
mod tests {
    use crate::executor::{captured_page::CapturedEntity, materialized_entities::MaterializedEntities, retrieved_again::settled};
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
    };
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};
    use std::sync::Arc;

    const SPEED: &str = "https://example.org/speed";
    const BRAND: &str = "https://example.org/brand";

    fn at(hour: u32) -> DateTime<Utc> {
        text_of(hour).parse().expect("an instant")
    }

    fn text_of(hour: u32) -> String {
        format!("2026-11-06T{hour:02}:00:00Z")
    }

    /// The expanded member naming `hour`.
    fn date_time(hour: u32) -> Value {
        json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": text_of(hour)}])
    }

    /// A Property of `value`, modified at `hour`.
    fn property(value: i64, hour: u32, dataset_id: Option<&str>) -> Value {
        let mut instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}],
            "https://uri.etsi.org/ngsi-ld/createdAt": date_time(1),
            "https://uri.etsi.org/ngsi-ld/modifiedAt": date_time(hour)
        });
        if let Some(dataset_id) = dataset_id {
            instance["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset_id}]);
        }
        instance
    }

    /// `instance`, valid until `hour`.
    fn until(mut instance: Value, hour: u32) -> Value {
        instance["https://uri.etsi.org/ngsi-ld/expiresAt"] = date_time(hour);
        instance
    }

    fn state(attributes: &[(&str, Vec<Value>)], entity_type: &str, scope: Option<&str>, expires_at: Option<u32>) -> Arc<EntityState> {
        let mut node = json!({"@id": "urn:ngsi-ld:Vehicle:1", "@type": [entity_type]});
        for (name, instances) in attributes {
            node[*name] = json!(instances);
        }
        if let Some(scope) = scope {
            node["https://uri.etsi.org/ngsi-ld/scope"] = json!([{"@value": scope}]);
        }
        if let Some(hour) = expires_at {
            node = until(node, hour);
        }
        Arc::new(EntityState::from_slice(json!([node]).to_string().as_bytes()).expect("a stored state"))
    }

    fn vehicle(attributes: &[(&str, Vec<Value>)]) -> Arc<EntityState> {
        state(attributes, "https://example.org/Vehicle", None, None)
    }

    fn times(created: Option<u32>, modified: Option<u32>) -> EntitySystemTimes {
        EntitySystemTimes {
            created_at: created.map(at),
            modified_at: modified.map(at),
            deleted_at: None,
        }
    }

    fn retrieved(state: Arc<EntityState>, system_times: EntitySystemTimes) -> CapturedEntity {
        CapturedEntity {
            state,
            system_times,
            replaces: None,
        }
    }

    /// The entity stored of `held` and `later`, both retrieved with the same times.
    fn both(held: &Arc<EntityState>, later: &Arc<EntityState>) -> Option<CapturedEntity> {
        settled(
            Arc::clone(held),
            retrieved(Arc::clone(later), times(None, None)),
            &MaterializedEntities::default(),
            at(12),
        )
    }

    /// The `modifiedAt` hour of every instance of every attribute of `entity`.
    fn instances(entity: &EntityState) -> Vec<(&str, Option<String>, Option<SystemInstant>)> {
        entity
            .attributes()
            .iter()
            .flat_map(|(name, held)| {
                held.iter()
                    .map(move |(dataset_id, instance)| (AttributeName::as_str(name), dataset_id.map(ToString::to_string), instance.modified_at()))
            })
            .collect()
    }

    /// Clause 5.16.1.4: what either query retrieved is stored, an instance both
    /// did once, the one modified later (clause 4.5.5.3) whichever came first.
    #[test]
    fn two_queries_store_every_instance_either_retrieved() {
        let dataset = "urn:ngsi-ld:Dataset:a";
        let held = vehicle(&[(SPEED, vec![property(10, 5, None), property(30, 5, Some(dataset))])]);
        let later = vehicle(&[(SPEED, vec![property(20, 8, None)]), (BRAND, vec![property(1, 3, None)])]);
        for (first, second) in [(&held, &later), (&later, &held)] {
            let stored = both(first, second).expect("something new");
            let mut kept = instances(&stored.state);
            kept.sort();
            let instant = |hour| Some(SystemInstant::new(at(hour)));
            assert_eq!(
                kept,
                vec![
                    (BRAND, None, instant(3)),
                    (SPEED, None, instant(8)),
                    (SPEED, Some(dataset.to_owned()), instant(5))
                ]
            );
            assert_eq!(stored.replaces.as_ref(), Some(first));
        }
    }

    #[test]
    fn a_later_query_that_retrieves_nothing_new_writes_nothing() {
        let held = vehicle(&[(SPEED, vec![property(10, 5, None)]), (BRAND, vec![property(1, 3, None)])]);
        for later in [vehicle(&[(SPEED, vec![property(10, 5, None)])]), vehicle(&[]), Arc::clone(&held)] {
            assert!(both(&held, &later).is_none(), "{later:?}");
        }
    }

    /// Clauses 4.16 and 4.18: the types and the Scopes of both versions are the
    /// entity's.
    #[test]
    fn the_types_and_the_scopes_of_both_are_stored() {
        let held = state(&[], "https://example.org/Vehicle", Some("/a"), None);
        let later = state(&[], "https://example.org/Car", Some("/b"), None);
        let stored = both(&held, &later).expect("something new").state;
        assert_eq!(stored.types().as_slice().len(), 2);
        assert_eq!(stored.scope().map(|scopes| scopes.as_slice().len()), Some(2));
    }

    /// Clause 4.5.5.3 discards an instance past its `expiresAt` first, so one that
    /// expired in the branch gives way to the version the later query retrieved,
    /// whichever was modified later. The entity a client gave more time keeps it.
    #[test]
    fn an_instance_that_expired_in_the_branch_gives_way() {
        let held = state(&[(SPEED, vec![property(10, 9, None)])], "https://example.org/Vehicle", None, Some(11));
        let later = state(
            &[(SPEED, vec![until(property(20, 5, None), 20)])],
            "https://example.org/Vehicle",
            None,
            Some(20),
        );
        let stored = both(&held, &later).expect("something new").state;
        assert_eq!(instances(&stored), vec![(SPEED, None, Some(SystemInstant::new(at(5))))]);
        assert_eq!(stored.expires_at().map(NgsiLdDateTime::get), Some(at(20)));
    }

    /// Clause 4.8: the entity was entered at the earlier `createdAt` and modified
    /// last at the later `modifiedAt`, and a holder that knows neither says
    /// nothing, whichever query met it first.
    #[test]
    fn the_times_of_an_entity_do_not_depend_on_the_order_of_the_queries() {
        let entity = vehicle(&[(SPEED, vec![property(10, 5, None)])]);
        for (first, second, spanning) in [
            (times(Some(1), Some(5)), times(Some(2), Some(8)), times(Some(1), Some(8))),
            (times(Some(1), Some(5)), times(None, None), times(Some(1), Some(5))),
        ] {
            for (earlier, later) in [(first, second), (second, first)] {
                let mut materialized = MaterializedEntities::default();
                materialized.store(vec![(entity.id().clone(), earlier)]);
                let stored = settled(Arc::clone(&entity), retrieved(Arc::clone(&entity), later), &materialized, at(12));
                assert_eq!(stored.map(|stored| stored.system_times), (earlier != spanning).then_some(spanning));
            }
        }
    }
}
