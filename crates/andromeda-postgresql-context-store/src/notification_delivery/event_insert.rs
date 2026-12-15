//! Writing one write's notification events, then the deliveries they owe.

use crate::{
    entity_state_record::state_record::{EntityStateRecord, record_of},
    error::ContextStoreError,
    notification_delivery::{
        change_code::{stored_change_kind, stored_lifecycle},
        delivery_insert::queue_owed_deliveries,
        event_commit::{CommittedAt, EventCommit},
        rows::NewNotificationEvent,
    },
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_change::EntityLifecycle;
use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::notification::NotificationEvents;
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_shapes::{ShapedStatement, StatementShapes},
    statement_slot::Slot,
};
use chrono::{DateTime, Utc};
use sea_query::{InsertStatement, Keyword, OnConflict, Query, SimpleExpr};
use sqlx::{Postgres, Transaction};

/// Persist the notification events of one write and the deliveries they owe.
///
/// Runs in the caller's transaction, which is the transaction that writes the
/// entities themselves: a subscriber is never told about a change that was
/// rolled back, and a change that landed never loses its notification.
///
/// Two statements, however many events and subscribers the write has: the
/// events are inserted in one statement and their surrogate keys read back,
/// then every `(event, subscription)` pair the write owes is inserted in one
/// set-write from parallel arrays ([`queue_owed_deliveries`]). sea-query cannot express a
/// single data-modifying CTE (`WITH inserted AS (INSERT … RETURNING)
/// INSERT …`), and the two statements inside the one transaction are
/// equivalent: the second names only the event keys the first returned.
///
/// Every event records the instant of the commit that made its change, as
/// `commit` names it, which its deliveries are compared with and start due at.
///
/// Each state an event carries is stored as one `entity_state_record`, its
/// names as the keys `keys` holds for them; the caller resolved every name the
/// states mention in the same transaction.
///
/// An event with no matching subscription is not the caller's to pass: the
/// caller drops it, so no payload is written that no delivery references.
///
/// A subscription that disappears between matching and committing is filtered
/// out by the join the delivery insert makes against `subscriptions`, and
/// therefore produces no delivery row. That is the same outcome its deletion
/// would have produced a moment later through the cascade, and the event it
/// leaves behind is reaped as an orphan. The join key-share locks each row it
/// keeps, so a deletion still in flight is waited out rather than raced: the
/// write never fails on a subscription an unrelated request is deleting.
///
/// # Errors
///
/// Returns [`ContextStoreError::OrdinalOutOfRange`] when an event ordinal is
/// outside the range storage represents, [`ContextStoreError::StateRecord`]
/// when a state has no record under `keys`, and
/// [`ContextStoreError::Database`] when a statement fails.
pub async fn insert_events_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    target: &ContextTarget,
    record: &WriteRecord,
    commit: EventCommit,
    events: &[NewNotificationEvent<'_>],
    keys: &NameKeys,
) -> Result<(), ContextStoreError> {
    if events.is_empty() {
        return Ok(());
    }

    let rows = events.iter().map(|event| EventRow::of(event, keys)).collect::<Result<Vec<_>, _>>()?;
    // The conflict clause suppresses a replayed event, so a replay reads back
    // only the events this transaction actually inserted; every one of them is
    // then owed its deliveries.
    let inserted: Vec<(i64, i32)> = insert_events_statement(target, record, commit, rows)?
        .into_query_as()
        .fetch_all(&mut **tx)
        .await?;

    queue_owed_deliveries(tx, target, events, &inserted, commit).await
}

/// The values one event row binds.
#[derive(Debug)]
struct EventRow<'a> {
    /// `event_ordinal`.
    event_ordinal: i32,
    /// `lifecycle`.
    lifecycle: i16,
    /// `entity_id`.
    entity_id: &'a str,
    /// `change_kinds`.
    change_kinds: Vec<i16>,
    /// `change_attribute_name_keys`.
    change_attribute_name_keys: Vec<i32>,
    /// `change_dataset_ids`, a NULL element for a default instance.
    change_dataset_ids: Vec<Option<&'a str>>,
    /// `entity_snapshot`, bound only when present.
    entity_snapshot: Option<EntityStateRecord>,
    /// `previous_snapshot`, bound only when present.
    previous_snapshot: Option<EntityStateRecord>,
    /// `entity_created_at`.
    entity_created_at: Option<DateTime<Utc>>,
    /// `entity_modified_at`.
    entity_modified_at: Option<DateTime<Utc>>,
    /// `entity_expires_at`.
    entity_expires_at: Option<DateTime<Utc>>,
}

impl<'a> EventRow<'a> {
    /// The row `event` is stored as.
    ///
    /// A deletion's removed state is its previous state too, so the state is
    /// stored once, as `entity_snapshot`, and a claim reads it back as both.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the ordinal is out of the stored
    /// range or a state has no record under `keys`.
    fn of(event: &NewNotificationEvent<'a>, keys: &NameKeys) -> Result<EventRow<'a>, ContextStoreError> {
        let (entity_snapshot, previous_snapshot) = match event.change.lifecycle {
            EntityLifecycle::Deleted => (event.entity_snapshot.or(event.previous_snapshot), None),
            EntityLifecycle::Created | EntityLifecycle::Modified => (event.entity_snapshot, event.previous_snapshot),
        };
        let record = |state: Option<&EntityState>| state.map(|state| record_of(state, keys)).transpose();
        Ok(EventRow {
            event_ordinal: event.ordinal.as_i32()?,
            lifecycle: stored_lifecycle(event.change.lifecycle).code(),
            entity_id: event.entity_id.as_str(),
            change_kinds: event.change.instances.iter().map(|instance| stored_change_kind(instance.kind).code()).collect(),
            change_attribute_name_keys: event.change_attribute_name_keys.iter().map(|key| key.get()).collect(),
            change_dataset_ids: event
                .change
                .instances
                .iter()
                .map(|instance| instance.key.dataset_id.as_ref().map(Identifier::as_str))
                .collect(),
            entity_snapshot: record(entity_snapshot)?,
            previous_snapshot: record(previous_snapshot)?,
            entity_created_at: event.sys_attrs_snapshot.map(|sys_attrs| sys_attrs.created_at),
            entity_modified_at: event.sys_attrs_snapshot.map(|sys_attrs| sys_attrs.modified_at),
            entity_expires_at: event.sys_attrs_snapshot.and_then(|sys_attrs| sys_attrs.expires_at),
        })
    }

    /// Supply the row's values to a run, `recorded_at` and `write_id` the
    /// slots of the write's instant and identity every row shares, and return
    /// their slots.
    ///
    /// A state is one `entity_state_record`, a composite sea-query cannot
    /// carry, so it is an external value; an absent state has no slot.
    fn supplied(self, arguments: &mut StatementArguments<'a>, recorded_at: Slot, write_id: Slot) -> EventRowSlots {
        EventRowSlots {
            recorded_at,
            write_id,
            event_ordinal: arguments.value(self.event_ordinal),
            lifecycle: arguments.value(self.lifecycle),
            entity_id: arguments.value(self.entity_id),
            change_kinds: arguments.value(self.change_kinds),
            change_attribute_name_keys: arguments.value(self.change_attribute_name_keys),
            change_dataset_ids: arguments.value(self.change_dataset_ids),
            entity_snapshot: self.entity_snapshot.map(|state| arguments.external(state)),
            previous_snapshot: self.previous_snapshot.map(|state| arguments.external(state)),
            entity_created_at: arguments.value(self.entity_created_at),
            entity_modified_at: arguments.value(self.entity_modified_at),
            entity_expires_at: arguments.value(self.entity_expires_at),
        }
    }
}

/// The slots one event row's values are supplied in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct EventRowSlots {
    /// `created_at`, the write's instant.
    recorded_at: Slot,
    /// `write_id`.
    write_id: Slot,
    /// `event_ordinal`.
    event_ordinal: Slot,
    /// `lifecycle`.
    lifecycle: Slot,
    /// `entity_id`.
    entity_id: Slot,
    /// `change_kinds`.
    change_kinds: Slot,
    /// `change_attribute_name_keys`.
    change_attribute_name_keys: Slot,
    /// `change_dataset_ids`.
    change_dataset_ids: Slot,
    /// `entity_snapshot`, `None` when the row stores none.
    entity_snapshot: Option<Slot>,
    /// `previous_snapshot`, `None` when the row stores none.
    previous_snapshot: Option<Slot>,
    /// `entity_created_at`.
    entity_created_at: Slot,
    /// `entity_modified_at`.
    entity_modified_at: Slot,
    /// `entity_expires_at`.
    entity_expires_at: Slot,
}

impl EventRowSlots {
    /// The row's values in column order, `committed_at` the instant of the
    /// commit that made the change, an absent state the literal `NULL`.
    fn values(&self, committed_at: CommittedAt) -> [SimpleExpr; 14] {
        let state = |state: Option<Slot>| match state {
            Some(state) => cast(state.expr(), PostgresType::EntityStateRecord),
            None => SimpleExpr::Keyword(Keyword::Null),
        };
        [
            self.recorded_at.expr(),
            committed_at.expr(),
            self.write_id.expr(),
            self.event_ordinal.expr(),
            self.lifecycle.expr(),
            self.entity_id.expr(),
            self.change_kinds.expr(),
            self.change_attribute_name_keys.expr(),
            self.change_dataset_ids.expr(),
            state(self.entity_snapshot),
            state(self.previous_snapshot),
            self.entity_created_at.expr(),
            self.entity_modified_at.expr(),
            self.entity_expires_at.expr(),
        ]
    }
}

/// The shape of one events insert: its branch, what its rows write
/// `committed_at` with, and the slots of every row. The slots of a run follow
/// from how many rows it inserts and which states each stores, which is all
/// its text depends on.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct EventsShape {
    /// The branch the events are inserted in.
    target: ContextTarget,
    /// What every row writes `committed_at` with.
    committed_at: CommittedAt,
    /// The slots of each row, in row order.
    rows: Vec<EventRowSlots>,
}

/// The text of the events insert, by shape.
static EVENT_INSERTS: StatementShapes<EventsShape> = StatementShapes::new();

/// Insert every event of `rows`, the events of the write `record` stamps, in
/// a single statement, returning the surrogate key and ordinal of each event
/// actually written.
///
/// A change's `datasetId`s are an array with NULL elements and a state is an
/// `entity_state_record`, which travels as an external value.
///
/// `ON CONFLICT (write_id, event_ordinal) DO NOTHING` is what makes a commit
/// replayed under its original write identity insert no second copy of an event
/// it already wrote: a conflicted event returns no row, so the caller enqueues
/// no delivery for it either. The conflict target is the columns
/// `uq_notification_events_write_identity` is declared on, which is the unique
/// index PostgreSQL matches the conflict against.
fn insert_events_statement<'a>(
    target: &ContextTarget,
    record: &WriteRecord,
    commit: EventCommit,
    rows: Vec<EventRow<'a>>,
) -> Result<ShapedStatement<'a>, ContextStoreError> {
    let mut arguments = StatementArguments::default();
    let committed_at = commit.supplied(&mut arguments);
    let recorded_at = arguments.value(record.recorded_at());
    let write_id = arguments.value(record.write_id().as_uuid());
    let rows = rows.into_iter().map(|row| row.supplied(&mut arguments, recorded_at, write_id)).collect();
    let shape = EventsShape {
        target: target.clone(),
        committed_at,
        rows,
    };
    EVENT_INSERTS.try_shaped(&shape, arguments, events_insert)
}

/// The insert of the events `shape` describes.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if a row ever stops matching
/// the column list, which its fixed width makes unreachable.
fn events_insert(shape: &EventsShape) -> Result<InsertStatement, ContextStoreError> {
    let mut statement = Query::insert();
    statement.into_table(table_of(&shape.target, NotificationEvents::Table)).columns([
        NotificationEvents::CreatedAt,
        NotificationEvents::CommittedAt,
        NotificationEvents::WriteId,
        NotificationEvents::EventOrdinal,
        NotificationEvents::Lifecycle,
        NotificationEvents::EntityId,
        NotificationEvents::ChangeKinds,
        NotificationEvents::ChangeAttributeNameKeys,
        NotificationEvents::ChangeDatasetIds,
        NotificationEvents::EntitySnapshot,
        NotificationEvents::PreviousSnapshot,
        NotificationEvents::EntityCreatedAt,
        NotificationEvents::EntityModifiedAt,
        NotificationEvents::EntityExpiresAt,
    ]);
    for row in &shape.rows {
        statement.values(row.values(shape.committed_at))?;
    }
    statement
        .on_conflict(
            OnConflict::columns([NotificationEvents::WriteId, NotificationEvents::EventOrdinal])
                .do_nothing()
                .to_owned(),
        )
        .returning(Query::returning().columns([NotificationEvents::EventKey, NotificationEvents::EventOrdinal]));
    Ok(statement)
}

#[cfg(test)]
mod tests {
    use crate::{
        notification_delivery::{
            event_commit::EventCommit,
            event_insert::{EventRow, insert_events_statement},
            rows::NewNotificationEvent,
        },
        statement_text::text_of_query,
    };
    use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey, write_ordinal::WriteOrdinal, write_record::WriteRecord};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_entity::{
        entity_state::EntityState,
        entity_types::EntityTypes,
        reads::{
            attribute_change::{AttributeChange, AttributeChangeKind},
            attribute_instance_key::AttributeInstanceKey,
        },
    };
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
    use andromeda_ngsi_ld_model::{
        entity_change::{EntityChange, EntityLifecycle},
        notification::SysAttrsSnapshot,
    };
    use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use chrono::{TimeZone, Utc};

    const VEHICLE: &str = "https://example.org/Vehicle";

    fn target() -> ContextTarget {
        ContextTarget::Live
    }

    fn entity() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid entity URI")
    }

    /// The `Vehicle` entity the events record a change of.
    fn vehicle() -> EntityState {
        EntityState::new(entity(), EntityTypes::one(VEHICLE.parse().expect("a valid type name")))
    }

    /// The keys the commit resolved for the `Vehicle` state.
    fn keys() -> NameKeys {
        let vehicle: EntityTypeName = VEHICLE.parse().expect("a valid type name");
        NameKeys::new(ResolvedNames::default(), ResolvedNames::from_pairs([(vehicle, EntityTypeNameKey::from(4))]))
    }

    fn subscription(key: i64) -> SubscriptionKey {
        SubscriptionKey::try_from(key).expect("a positive subscription key")
    }

    /// A change through `lifecycle` that updated `speed` and deleted the
    /// `urn:dataset:a` instance of `name`.
    fn change(lifecycle: EntityLifecycle) -> EntityChange {
        let instance = |attribute: &str, dataset: Option<&str>, kind: AttributeChangeKind| AttributeChange {
            key: AttributeInstanceKey {
                attr: attribute.parse().expect("a valid attribute name"),
                dataset_id: dataset.map(|raw| raw.parse().expect("a valid dataset URI")),
            },
            kind,
        };
        EntityChange::new(
            lifecycle,
            vec![
                instance("https://example.org/speed", None, AttributeChangeKind::Updated),
                instance("https://example.org/name", Some("urn:dataset:a"), AttributeChangeKind::Deleted),
            ],
        )
    }

    fn event<'a>(entity: &'a Identifier, change: &'a EntityChange, ordinal: u32, subscriptions: &[i64], snapshot: &'a EntityState) -> NewNotificationEvent<'a> {
        NewNotificationEvent {
            ordinal: WriteOrdinal::at(ordinal),
            change,
            entity_id: entity,
            change_attribute_name_keys: vec![AttributeNameKey::from(7), AttributeNameKey::from(9)],
            entity_snapshot: Some(snapshot),
            previous_snapshot: None,
            sys_attrs_snapshot: None,
            subscription_keys: subscriptions.iter().map(|key| subscription(*key)).collect(),
        }
    }

    fn statement(events: &[NewNotificationEvent<'_>]) -> String {
        statement_of(events, EventCommit::ThisTransaction)
    }

    fn statement_of(events: &[NewNotificationEvent<'_>], commit: EventCommit) -> String {
        let keys = keys();
        let rows = events
            .iter()
            .map(|event| EventRow::of(event, &keys).expect("a representable event"))
            .collect::<Vec<_>>();
        text_of_query(
            insert_events_statement(&target(), &WriteRecord::mint(Utc::now()), commit, rows)
                .expect("a valid insert")
                .into_query(),
        )
    }

    #[test]
    fn a_replayed_write_inserts_no_second_copy_of_an_event_it_already_wrote() {
        let entity = entity();
        let snapshot = vehicle();
        let change = change(EntityLifecycle::Modified);
        let sql = statement(&[event(&entity, &change, 3, &[1], &snapshot)]);
        assert!(sql.contains(r#"ON CONFLICT ("write_id", "event_ordinal") DO NOTHING"#), "{sql}");
        assert!(sql.contains(r#"RETURNING "event_key", "event_ordinal""#), "{sql}");
    }

    /// Every row records the write's instant, its commit's instant and its
    /// identity first; a change committed by the inserting transaction takes
    /// that transaction's timestamp.
    #[test]
    fn every_event_of_a_write_records_its_instant_commit_and_identity() {
        let entity = entity();
        let snapshot = vehicle();
        let change = change(EntityLifecycle::Modified);
        let sql = statement(&[event(&entity, &change, 3, &[1], &snapshot), event(&entity, &change, 4, &[1], &snapshot)]);
        assert!(sql.contains(r#"("created_at", "committed_at", "write_id","#), "{sql}");
        assert!(sql.contains("VALUES ($1, NOW(), $2, $3,"), "{sql}");
        assert!(sql.contains("($12, NOW(), $13, $14,"), "{sql}");
    }

    /// A replay queues the events of a change an earlier commit made, so each
    /// row binds that commit's instant rather than the replay's timestamp.
    #[test]
    fn a_replayed_event_records_the_instant_of_the_commit_that_made_the_change() {
        let entity = entity();
        let snapshot = vehicle();
        let change = change(EntityLifecycle::Modified);
        let earlier = EventCommit::Earlier(StoreInstant::new(Utc::now()));
        let sql = statement_of(&[event(&entity, &change, 3, &[1], &snapshot)], earlier);
        assert!(sql.contains("VALUES ($1, $2, $3, $4,"), "{sql}");
        assert!(!sql.contains("NOW()"), "{sql}");
    }

    #[test]
    fn the_event_row_carries_every_changed_instance_position_for_position() {
        let entity = entity();
        let change = change(EntityLifecycle::Modified);
        let snapshot = vehicle();
        let row = EventRow::of(&event(&entity, &change, 3, &[1], &snapshot), &keys()).expect("a representable event");
        // Modified is lifecycle number 2; the instances are updated (2) then
        // deleted (3), keyed 7 and 9, the first the default instance.
        pretty_assertions::assert_eq!(row.lifecycle, 2);
        pretty_assertions::assert_eq!(row.change_kinds, vec![2, 3]);
        pretty_assertions::assert_eq!(row.change_attribute_name_keys, vec![7, 9]);
        pretty_assertions::assert_eq!(row.change_dataset_ids, vec![None, Some("urn:dataset:a")]);
    }

    #[test]
    fn an_ordinal_beyond_the_stored_range_fails_rather_than_wrapping() {
        let entity = entity();
        let snapshot = vehicle();
        let change = change(EntityLifecycle::Modified);
        assert!(EventRow::of(&event(&entity, &change, u32::MAX, &[1], &snapshot), &keys()).is_err());
    }

    /// A state whose type the commit did not key has no record.
    #[test]
    fn a_state_whose_type_has_no_key_is_refused() {
        let entity = entity();
        let snapshot = vehicle();
        let change = change(EntityLifecycle::Modified);
        assert!(EventRow::of(&event(&entity, &change, 1, &[1], &snapshot), &NameKeys::default()).is_err());
    }

    #[test]
    fn a_snapshot_is_bound_as_one_entity_state_record() {
        let entity = entity();
        let change = change(EntityLifecycle::Modified);
        let (current, previous) = (vehicle(), vehicle());
        let mut modification = event(&entity, &change, 1, &[1], &current);
        modification.previous_snapshot = Some(&previous);
        let sql = statement(&[modification]);
        pretty_assertions::assert_eq!(sql.matches("::entity_state_record").count(), 2, "{sql}");
        assert!(sql.contains("::entity_state_record, $9, $10, $11)"), "{sql}");
        assert!(!sql.contains("json"), "{sql}");
    }

    /// Clause 5.8.6 notifies a deletion with the removed Entity, which is
    /// also its previous state: the state is stored once.
    #[test]
    fn a_deletion_writes_its_removed_state_once() {
        let entity = entity();
        let change = change(EntityLifecycle::Deleted);
        let removed = vehicle();
        let mut deletion = event(&entity, &change, 1, &[1], &removed);
        deletion.previous_snapshot = Some(&removed);
        let row = EventRow::of(&deletion, &keys()).expect("a representable event");
        assert!(row.entity_snapshot.is_some());
        assert!(row.previous_snapshot.is_none());
        let sql = statement(&[deletion]);
        assert!(sql.contains("::entity_state_record, NULL, $9, $10, $11)"), "{sql}");
    }

    /// A deletion handed its removed state as the previous state alone still
    /// stores it, as `entity_snapshot`.
    #[test]
    fn a_deletion_handed_only_its_previous_state_stores_it_as_the_removed_state() {
        let entity = entity();
        let change = change(EntityLifecycle::Deleted);
        let removed = vehicle();
        let mut deletion = event(&entity, &change, 1, &[1], &removed);
        deletion.entity_snapshot = None;
        deletion.previous_snapshot = Some(&removed);
        let row = EventRow::of(&deletion, &keys()).expect("a representable event");
        assert!(row.entity_snapshot.is_some_and(|record| record.entity_type_name_keys == vec![4]));
        assert!(row.previous_snapshot.is_none());
    }

    /// A deletion's removed entity can no longer be read back at delivery, so
    /// its clause 4.8 system attributes are written beside its snapshot.
    #[test]
    fn a_deletion_writes_the_removed_entitys_system_attributes() {
        let entity = entity();
        let change = change(EntityLifecycle::Deleted);
        let removed = vehicle();
        let created_at = Utc.timestamp_opt(1_700_000_000, 0).single().expect("a representable instant");
        let modified_at = Utc.timestamp_opt(1_700_000_100, 0).single().expect("a representable instant");
        let sys_attrs = SysAttrsSnapshot {
            created_at,
            modified_at,
            expires_at: None,
        };
        let mut deletion = event(&entity, &change, 1, &[1], &removed);
        deletion.sys_attrs_snapshot = Some(&sys_attrs);
        let row = EventRow::of(&deletion, &keys()).expect("a representable event");
        pretty_assertions::assert_eq!(
            (row.entity_created_at, row.entity_modified_at, row.entity_expires_at),
            (Some(created_at), Some(modified_at), None)
        );
    }

    /// A change stores no system attributes and no snapshot it was not
    /// handed.
    #[test]
    fn a_change_without_system_attributes_stores_nulls() {
        let entity = entity();
        let change = change(EntityLifecycle::Modified);
        let current = vehicle();
        let row = EventRow::of(&event(&entity, &change, 1, &[1], &current), &keys()).expect("a representable event");
        assert!(row.previous_snapshot.is_none());
        assert!(row.entity_created_at.is_none() && row.entity_modified_at.is_none() && row.entity_expires_at.is_none());
        let sql = statement(&[event(&entity, &change, 1, &[1], &current)]);
        assert!(sql.contains("::entity_state_record, NULL, $9, $10, $11)"), "{sql}");
    }
}
