//! Entities read back from their heads and their `current_attributes` rows,
//! and assembled into the states they store.
//!
//! A read gathers the heads and rows of every Entity it reads first, then looks
//! up the names of every key they hold, one lookup per dictionary for the whole
//! read, and only then assembles. Rows come in no order: each Entity's are put
//! in written order by their ordinal, and the Entities keep the order their
//! heads were read in.
//!
//! Each Entity is assembled on its own: one whose head past its key and
//! identifier, one of whose rows, or whose assembly does not read back is
//! named unreadable in its place, and the others assemble around it.
//!
//! The rows are read with their instances' own system times or without them,
//! as the read's [`InstanceSystemTimes`] asks; the heads always hold the
//! Entity's own.

use crate::{
    current_attribute::{
        read::{
            RowSelection,
            RowStatement,
            row_columns::{RowColumn, RowKey},
            row_of,
            rows_of,
        },
        row::{CurrentAttributeRow, RowSystemTimes},
    },
    entity::{entity_types::Search, mapper::stored_entity_key, repo::EntityRepository, stored_head::StoredHead, unreadable_entity::UnreadableEntity},
    entity_state_record::stored_state::StoredState,
    error::ContextStoreError,
    result_columns::ContractReader,
    store_invariant::StoreInvariant,
};
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{entity_snapshot::EntitySnapshot, port::retrieved_entity::RetrievedEntity};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
use andromeda_postgresql_attribute_instance::{
    name_keys::{HeldKeys, KeyNames},
    name_resolution::names_of,
};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_context_query::entity_head::{EntityHead, select_head};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_schema::current::{E, Entities, EntitySearch};
use andromeda_postgresql_stored_values::entity_key::EntityKey;
use foldhash::fast::RandomState;
use sea_query::{Expr, ExprTrait, JoinType, Query, SelectStatement};
use sqlx::postgres::PgRow;
use std::{collections::HashMap, sync::Arc};

/// An Entity as read, with the version its row stood at.
#[derive(Debug)]
pub(crate) struct VersionedEntity {
    /// The state and its system times.
    pub(crate) retrieved: RetrievedEntity,
    /// The version a write computed from this read states.
    pub(crate) version: EntityVersion,
}

impl VersionedEntity {
    /// The snapshot a read-modify-write states its precondition against.
    pub(crate) fn into_snapshot(self) -> EntitySnapshot {
        EntitySnapshot {
            state: self.retrieved.state,
            version: self.version,
            sys_attrs: self.retrieved.sys_attrs,
        }
    }
}

/// The Entities a read gathered, in the order their heads were read, each with
/// its rows.
///
/// Rows come in no order, so each row finds its Entity by the Entity's key.
/// The rows of one Entity mostly come one after another, so a row of the same
/// Entity as the row before it takes that row's place without a lookup; any
/// other row looks its Entity's place up in a map, hashed with foldhash, a fast
/// hasher randomly seeded per process. The keys are surrogates the database
/// assigns, never values a client chooses.
#[derive(Debug, Default)]
pub struct GatheredEntities {
    /// The Entities, in the order their heads were read.
    entities: Vec<GatheredEntity>,
    /// The place in `entities` of each Entity key a row may name.
    places: HashMap<EntityKey, usize, RandomState>,
    /// The Entity key the last held row named, with its place.
    last: Option<(EntityKey, usize)>,
}

/// One gathered Entity: its head and the rows held for it.
#[derive(Debug)]
struct GatheredEntity {
    /// The head, read back or naming its Entity unreadable.
    head: Result<StoredHead, UnreadableEntity>,
    /// The rows that read back, in no order.
    rows: Vec<CurrentAttributeRow<Option<RowSystemTimes>>>,
    /// The first row that did not read back, which makes the Entity
    /// unreadable.
    fault: Option<ContextStoreError>,
}

impl GatheredEntities {
    /// The heads a statement read through
    /// [`select_head`](andromeda_postgresql_context_query::entity_head::select_head),
    /// one per result row.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the result's columns are not those
    /// of a head, or when a head's key or identifier does not read back.
    pub fn of_heads(rows: &[PgRow]) -> Result<GatheredEntities, ContextStoreError> {
        let mut heads = ContractReader::<EntityHead>::for_one_result();
        let mut gathered = GatheredEntities::default();
        for row in rows {
            let head = StoredHead::of(&heads.cells(row).map_err(StoreInvariant::from)?)?;
            let key = head.as_ref().ok().map(|head| head.key);
            gathered.push(key, head);
        }
        Ok(gathered)
    }

    /// The heads and rows a statement left-joining each Entity's rows to its
    /// head read, each row's own system times read as `instance_times` says
    /// the statement selected them: an Entity's head is read from the first
    /// result row that names it, and an Entity without rows contributes its
    /// head alone.
    /// The rows are read through `heads` and `attribute_rows`, which a read
    /// of one result in parts lends to every part.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the result's columns are not those
    /// of a head and its rows, or when a head's key or identifier does not
    /// read back.
    pub fn of_joined(
        rows: &[PgRow],
        instance_times: InstanceSystemTimes,
        heads: &mut ContractReader<EntityHead>,
        attribute_rows: &mut ContractReader<RowColumn>,
    ) -> Result<GatheredEntities, ContextStoreError> {
        let mut gathered = GatheredEntities::default();
        for row in rows {
            let head = heads.cells(row).map_err(StoreInvariant::from)?;
            let key = stored_entity_key(head.entity_key()?)?;
            if gathered.place(key).is_none() {
                gathered.push(Some(key), StoredHead::of(&head)?);
            }
            gathered.hold(key, row_of(&attribute_rows.cells(row).map_err(StoreInvariant::from)?, instance_times));
        }
        Ok(gathered)
    }

    /// Add the rows `statement`, built by
    /// [`rows_of`](crate::current_attribute::read::rows_of), read, each to
    /// its Entity, each row's own system times read as the statement
    /// selected them.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the result's columns are not those
    /// of the rows, or when a row's Entity key does not read back.
    pub fn add_rows(&mut self, rows: &[PgRow], statement: &RowStatement) -> Result<(), ContextStoreError> {
        let instance_times = statement.instance_times();
        let (mut keys, mut attribute_rows) = (ContractReader::<RowKey>::for_one_result(), ContractReader::<RowColumn>::for_one_result());
        for row in rows {
            let key = stored_entity_key(keys.cells(row).map_err(StoreInvariant::from)?.entity_key()?)?;
            self.hold(key, row_of(&attribute_rows.cells(row).map_err(StoreInvariant::from)?, instance_times));
        }
        Ok(())
    }

    /// Add the Entity `head` after the others, its rows to be held by `key`
    /// when the head names one. A second head of one key gets no rows.
    fn push(&mut self, key: Option<EntityKey>, head: Result<StoredHead, UnreadableEntity>) {
        let place = self.entities.len();
        if let Some(key) = key {
            self.places.entry(key).or_insert(place);
        }
        self.entities.push(GatheredEntity {
            head,
            rows: Vec::new(),
            fault: None,
        });
    }

    /// The place of the Entity `key`, the last row's place when that row named
    /// the same Entity.
    fn place(&self, key: EntityKey) -> Option<usize> {
        match self.last {
            Some((last, place)) if last == key => Some(place),
            Some(_) | None => self.places.get(&key).copied(),
        }
    }

    /// Hold the attribute row `read` for the Entity `key`, or its fault when
    /// it did not read back. A row of an Entity no head names belongs to no
    /// Entity the read returns and is dropped.
    fn hold(&mut self, key: EntityKey, read: Result<Option<CurrentAttributeRow<Option<RowSystemTimes>>>, ContextStoreError>) {
        let Some(place) = self.place(key) else {
            return;
        };
        self.last = Some((key, place));
        let Some(entity) = self.entities.get_mut(place) else {
            return;
        };
        match read {
            Ok(Some(row)) => entity.rows.push(row),
            Ok(None) => {}
            Err(fault) => {
                entity.fault.get_or_insert(fault);
            }
        }
    }

    /// The keys of the Entities whose heads read back, in the order they were
    /// read.
    #[must_use]
    pub fn keys(&self) -> Vec<EntityKey> {
        self.readable_heads().map(|head| head.key).collect()
    }

    /// The heads that read back, in read order.
    fn readable_heads(&self) -> impl Iterator<Item = &StoredHead> {
        self.entities.iter().filter_map(|entity| entity.head.as_ref().ok())
    }

    /// Every dictionary key the heads and rows hold, each once.
    pub(crate) fn held_keys(&self) -> HeldKeys {
        let mut held = HeldKeys::default();
        for row in self.entities.iter().flat_map(|entity| &entity.rows) {
            held.collect(&row.members, &row.sub_attributes);
        }
        held.types.extend(self.readable_heads().flat_map(|head| head.types.iter().copied()));
        held.distinct()
    }

    /// The states of the gathered Entities with their versions, in the order
    /// their heads were read, every key read back through `names`; an Entity
    /// whose head or a row did not read back, one with a type key that has no
    /// name or no type at all, and one whose rows do not assemble are named
    /// unreadable in their place.
    pub(crate) fn assemble(self, names: &KeyNames) -> Vec<Result<VersionedEntity, UnreadableEntity>> {
        self.entities.into_iter().map(|entity| entity.assemble(names)).collect()
    }

    /// The states of the gathered Entities with their versions, as
    /// [`assemble`](GatheredEntities::assemble) gives them, the names of every
    /// key they hold looked up once in `attribute_names` and
    /// `entity_type_names`.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a dictionary lookup fails.
    pub(crate) async fn versioned_through(
        self,
        attribute_names: &dyn NameLookup<AttributeName>,
        entity_type_names: &dyn NameLookup<EntityTypeName>,
    ) -> Result<Vec<Result<VersionedEntity, UnreadableEntity>>, ContextStoreError> {
        let names = names_of(&self.held_keys(), attribute_names, entity_type_names).await?;
        Ok(self.assemble(&names))
    }
}

impl GatheredEntity {
    /// The state of the Entity with its version, every key read back through
    /// `names`, or the Entity named unreadable.
    fn assemble(self, names: &KeyNames) -> Result<VersionedEntity, UnreadableEntity> {
        let head = self.head?;
        if let Some(fault) = self.fault {
            return Err(UnreadableEntity {
                id: head.id,
                fault: Box::new(fault),
            });
        }
        let stored = StoredState {
            types: head.types,
            scope: head.scope,
            expires_at: head.sys_attrs.expires_at,
            rows: self.rows,
        };
        match stored.assemble(&head.id, names) {
            Ok(state) => Ok(VersionedEntity {
                retrieved: RetrievedEntity {
                    state: Arc::new(state),
                    sys_attrs: head.sys_attrs,
                },
                version: head.version,
            }),
            Err(fault) => Err(UnreadableEntity {
                id: head.id,
                fault: Box::new(fault.into()),
            }),
        }
    }
}

/// The heads of Entities, for a caller to filter, order and window:
///
/// ```sql
/// SELECT <head> FROM entities e JOIN entity_search s ON s.entity_key = e.entity_key
/// ```
pub(crate) fn heads_statement(target: &ContextTarget) -> SelectStatement {
    let mut statement = Query::select();
    select_head(&mut statement, E, Search);
    statement.from_as(table_of(target, Entities::Table), E).join_as(
        JoinType::InnerJoin,
        table_of(target, EntitySearch::Table),
        Search,
        Expr::col((Search, EntitySearch::EntityKey)).equals((E, Entities::EntityKey)),
    );
    statement
}

impl EntityRepository {
    /// The Entities whose heads a statement read into `heads`, each with the
    /// version its row stood at and the rows `selection` takes, in the order
    /// of their heads, each one that does not read back named unreadable in
    /// its place. Each row's instance carries its own system times unless
    /// `instance_times` lets the read leave them out.
    ///
    /// The rows are a second statement on `lane`, by the keys of the heads; it
    /// is not sent when no head read back or the selection takes no row.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the row read or a dictionary lookup
    /// fails, or when a head's key or identifier does not read back.
    pub(crate) async fn versioned_entities_of_heads(
        &self,
        lane: PoolLane,
        target: &ContextTarget,
        heads: &[PgRow],
        selection: &RowSelection,
        instance_times: InstanceSystemTimes,
    ) -> Result<Vec<Result<VersionedEntity, UnreadableEntity>>, ContextStoreError> {
        let mut gathered = GatheredEntities::of_heads(heads)?;
        let keys = gathered.keys();
        if !keys.is_empty() && !selection.takes_none() {
            let statement = rows_of(target, &keys, selection, instance_times);
            let rows = self.fetch_on(lane, statement.select()).await?;
            gathered.add_rows(&rows, &statement)?;
        }
        self.versioned(gathered).await
    }

    /// The states of the Entities `gathered` holds, in the order their heads
    /// were read, the names of every key they hold looked up once, each one
    /// that does not read back named unreadable in its place.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a dictionary lookup fails.
    pub(crate) async fn assembled(&self, gathered: GatheredEntities) -> Result<Vec<Result<RetrievedEntity, UnreadableEntity>>, ContextStoreError> {
        Ok(retrieved(self.versioned(gathered).await?))
    }

    /// [`assembled`](EntityRepository::assembled), each Entity with the
    /// version its row stood at.
    ///
    /// # Errors
    ///
    /// As [`assembled`](EntityRepository::assembled).
    pub(crate) async fn versioned(&self, gathered: GatheredEntities) -> Result<Vec<Result<VersionedEntity, UnreadableEntity>>, ContextStoreError> {
        gathered.versioned_through(self.attribute_names.as_ref(), self.entity_type_names.as_ref()).await
    }
}

/// The states of `entities`, their versions dropped.
fn retrieved(entities: Vec<Result<VersionedEntity, UnreadableEntity>>) -> Vec<Result<RetrievedEntity, UnreadableEntity>> {
    entities.into_iter().map(|entity| entity.map(|entity| entity.retrieved)).collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::{
            flatten::flatten,
            round_trip_tests::read_with_times,
            row::{CurrentAttributeRow, RowSystemTimes},
        },
        entity::{
            stored_entities::{GatheredEntities, VersionedEntity, heads_statement},
            stored_entity_error::StoredEntityError,
            stored_head::StoredHead,
            unreadable_entity::{UnreadableEntity, every_entity},
        },
        error::ContextStoreError,
        result_columns::{
            contract_start,
            fixtures::{contract_names, described, selected_names},
        },
    };
    use andromeda_context_commit::entity_version::EntityVersion;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        entity_type_name::EntityTypeName,
        reference::NgsiLdReference,
        time::system_instant::SystemInstant,
    };
    use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
    use andromeda_postgresql_attribute_instance::name_keys::{KeyNames, NameKeys};
    use andromeda_postgresql_context_query::entity_head::EntityHead;
    use andromeda_postgresql_stored_values::{
        attribute_name_key::AttributeNameKey,
        entity_key::EntityKey,
        entity_type_name_key::EntityTypeNameKey,
        resolved_names::ResolvedNames,
    };
    use chrono::{TimeZone, Utc};
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;
    use sonic_rs::json;
    use std::cmp::Reverse;

    const EX: &str = "https://ex.org/";

    fn property(value: i64) -> sonic_rs::Value {
        json!([{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]}])
    }

    /// An Entity of type `Building` with the attributes `a`, `b` and `c` in
    /// that order, each holding `seed` plus its position.
    fn committed(id: &str, seed: i64) -> EntityState {
        let (a, b, c) = (format!("{EX}a"), format!("{EX}b"), format!("{EX}c"));
        let document = json!([{
            "@id": id,
            "@type": [format!("{EX}Building")],
            (a): property(seed),
            (b): property(seed + 1),
            (c): property(seed + 2),
        }]);
        let mut state = EntityState::from_slice(document.to_string().as_bytes()).expect("a stored entity");
        state.settle(
            None,
            SystemInstant::new(Utc.with_ymd_and_hms(2026, 10, 9, 12, 0, 0).single().expect("an instant")),
        );
        state
    }

    /// The keys of `a`, `b` and `c`, and the names behind them and behind
    /// the `Building` type key 9.
    fn names() -> (NameKeys, KeyNames) {
        let attributes: Vec<(AttributeName, AttributeNameKey)> = ["a", "b", "c"]
            .iter()
            .zip(1..)
            .map(|(name, key)| (format!("{EX}{name}").parse().expect("a name"), AttributeNameKey::from(key)))
            .collect();
        let building: EntityTypeName = format!("{EX}Building").parse().expect("a type");
        let keys = NameKeys::new(ResolvedNames::from_pairs(attributes.clone()), ResolvedNames::default());
        let names = KeyNames::from_pairs(
            attributes.into_iter().map(|(name, key)| (key, name)),
            [(EntityTypeNameKey::from(9), NgsiLdReference::from(&building))],
        );
        (keys, names)
    }

    fn head(key: i64, id: &str) -> StoredHead {
        let instant = Utc.with_ymd_and_hms(2026, 10, 9, 12, 0, 0).single().expect("an instant");
        StoredHead {
            key: EntityKey::try_from(key).expect("a surrogate key"),
            id: id.parse().expect("an identifier"),
            types: vec![EntityTypeNameKey::from(9)],
            scope: None,
            sys_attrs: SysAttrsSnapshot {
                created_at: instant,
                modified_at: instant,
                expires_at: None,
            },
            version: EntityVersion::new(key, 1),
        }
    }

    /// The Entities of `heads`, in that order, each readable one's rows held
    /// by its key.
    fn gathered(heads: impl IntoIterator<Item = Result<StoredHead, UnreadableEntity>>) -> GatheredEntities {
        let mut gathered = GatheredEntities::default();
        for head in heads {
            let key = head.as_ref().ok().map(|head| head.key);
            gathered.push(key, head);
        }
        gathered
    }

    /// The heads the expiry sweep reads are selected as the head reader
    /// reads them.
    #[test]
    fn the_heads_statement_selects_the_head_contract() {
        let selected = selected_names(&heads_statement(&ContextTarget::Live).to_string(PostgresQueryBuilder));
        assert_eq!(selected, contract_names::<EntityHead>().collect::<Vec<_>>());
        assert_eq!(contract_start::<EntityHead, _>(&described(selected)), Ok(0));
    }

    /// Stage one fixes the order of the page and stage two reads rows in no
    /// order: the Entities come back in head order, each one's attributes in
    /// ordinal order, whatever order the rows arrived in.
    #[test]
    fn rows_of_a_page_in_any_order_assemble_in_page_order() {
        let (keys, names) = names();
        let page = [
            (3, "urn:ngsi-ld:Building:c", 30),
            (1, "urn:ngsi-ld:Building:a", 10),
            (2, "urn:ngsi-ld:Building:b", 20),
        ];
        let mut gathered = gathered(page.iter().map(|(key, id, _)| Ok(head(*key, id))));
        let mut interleaved: Vec<(EntityKey, CurrentAttributeRow<Option<RowSystemTimes>>)> = Vec::new();
        for (key, id, seed) in page {
            let rows = flatten(committed(id, seed).attributes(), &keys).expect("the state flattens");
            interleaved.extend(
                rows.into_iter()
                    .map(|row| (EntityKey::try_from(key).expect("a surrogate key"), read_with_times(row))),
            );
        }
        interleaved.sort_by_key(|(key, row)| (Reverse(row.ordinal), key.get()));
        for (key, row) in interleaved {
            gathered.hold(key, Ok(Some(row)));
        }

        let assembled = every_entity(gathered.assemble(&names)).expect("the rows assemble");
        let ids: Vec<&str> = assembled.iter().map(|entity| entity.retrieved.state.id().as_str()).collect();
        assert_eq!(ids, vec!["urn:ngsi-ld:Building:c", "urn:ngsi-ld:Building:a", "urn:ngsi-ld:Building:b"]);
        for ((key, id, seed), entity) in page.iter().zip(&assembled) {
            assert_eq!(entity.retrieved.state.as_ref(), &committed(id, *seed));
            assert_eq!(entity.version, EntityVersion::new(*key, 1));
        }
    }

    /// An Entity whose every attribute was removed still reads back, with no
    /// attribute.
    #[test]
    fn an_entity_without_rows_assembles_without_attributes() {
        let (_, names) = names();
        let gathered = gathered([Ok(head(1, "urn:ngsi-ld:Building:a"))]);
        let assembled = every_entity(gathered.assemble(&names)).expect("the head assembles");
        assert!(assembled.first().is_some_and(|entity| entity.retrieved.state.attributes().is_empty()));
    }

    /// A type key the dictionary has no name for is a store fault, never an
    /// Entity without that type.
    #[test]
    fn a_type_key_without_a_name_is_refused() {
        let gathered = gathered([Ok(head(1, "urn:ngsi-ld:Building:a"))]);
        assert!(matches!(
            gathered.assemble(&KeyNames::default()).as_slice(),
            [Err(UnreadableEntity { fault, .. })] if matches!(**fault, ContextStoreError::StoredEntity(StoredEntityError::TypeKey(_)))
        ));
    }

    /// What each assembled entry is: the identifier of an Entity that read
    /// back, or of one named unreadable.
    fn outcome(entry: &Result<VersionedEntity, UnreadableEntity>) -> Result<&str, &str> {
        entry
            .as_ref()
            .map(|entity| entity.retrieved.state.id().as_str())
            .map_err(|unreadable| unreadable.id.as_str())
    }

    /// One Entity that does not assemble is named unreadable in its place, and
    /// the Entities before and after it still read back.
    #[test]
    fn an_entity_that_does_not_assemble_leaves_its_neighbours_readable() {
        let (_, names) = names();
        let mut untyped = head(2, "urn:ngsi-ld:Building:b");
        untyped.types = vec![EntityTypeNameKey::from(99)];
        let gathered = gathered([Ok(head(1, "urn:ngsi-ld:Building:a")), Ok(untyped), Ok(head(3, "urn:ngsi-ld:Building:c"))]);
        let assembled = gathered.assemble(&names);
        let outcomes: Vec<_> = assembled.iter().map(outcome).collect();
        assert_eq!(
            outcomes,
            vec![Ok("urn:ngsi-ld:Building:a"), Err("urn:ngsi-ld:Building:b"), Ok("urn:ngsi-ld:Building:c")]
        );
    }

    /// A row that did not read back makes only its own Entity unreadable,
    /// with that row's fault.
    #[test]
    fn a_row_that_does_not_read_back_makes_only_its_entity_unreadable() {
        let (keys, names) = names();
        let entities = [(1, "urn:ngsi-ld:Building:a"), (2, "urn:ngsi-ld:Building:b")];
        let mut gathered = gathered(entities.iter().map(|(key, id)| Ok(head(*key, id))));
        for (key, id) in entities {
            let rows = flatten(committed(id, 10).attributes(), &keys).expect("the state flattens");
            for row in rows {
                gathered.hold(EntityKey::try_from(key).expect("a surrogate key"), Ok(Some(read_with_times(row))));
            }
        }
        let faulty = EntityKey::try_from(2).expect("a surrogate key");
        gathered.hold(faulty, Err(StoredEntityError::Untyped.into()));
        gathered.hold(faulty, Err(StoredEntityError::TypeKey(EntityTypeNameKey::from(99)).into()));
        let assembled = gathered.assemble(&names);
        assert!(matches!(
            assembled.as_slice(),
            [Ok(_), Err(UnreadableEntity { id, fault })]
                if id.as_str() == "urn:ngsi-ld:Building:b" && matches!(**fault, ContextStoreError::StoredEntity(StoredEntityError::Untyped))
        ));
        assert_eq!(outcome(&assembled[0]), Ok("urn:ngsi-ld:Building:a"));
    }

    /// A head that did not read back keeps its place among the heads, and its
    /// rows are not asked for.
    #[test]
    fn an_unreadable_head_keeps_its_place_and_asks_for_no_rows() {
        let (_, names) = names();
        let gathered = gathered([
            Ok(head(1, "urn:ngsi-ld:Building:a")),
            Err(UnreadableEntity {
                id: "urn:ngsi-ld:Building:b".parse().expect("an identifier"),
                fault: Box::new(StoredEntityError::Untyped.into()),
            }),
            Ok(head(3, "urn:ngsi-ld:Building:c")),
        ]);
        assert_eq!(
            gathered.keys(),
            vec![
                EntityKey::try_from(1).expect("a surrogate key"),
                EntityKey::try_from(3).expect("a surrogate key")
            ]
        );
        let assembled = gathered.assemble(&names);
        let outcomes: Vec<_> = assembled.iter().map(outcome).collect();
        assert_eq!(
            outcomes,
            vec![Ok("urn:ngsi-ld:Building:a"), Err("urn:ngsi-ld:Building:b"), Ok("urn:ngsi-ld:Building:c")]
        );
    }

    /// A row of an Entity no head names belongs to no Entity the read
    /// returns: it is dropped, and the rows around it still find their own.
    #[test]
    fn a_row_of_an_entity_no_head_names_is_dropped() {
        let (keys, names) = names();
        let mut gathered = gathered([Ok(head(1, "urn:ngsi-ld:Building:a"))]);
        let mut rows = flatten(committed("urn:ngsi-ld:Building:a", 10).attributes(), &keys)
            .expect("the state flattens")
            .into_iter()
            .map(read_with_times);
        let key = EntityKey::try_from(1).expect("a surrogate key");
        gathered.hold(key, Ok(rows.next()));
        gathered.hold(EntityKey::try_from(7).expect("a surrogate key"), Err(StoredEntityError::Untyped.into()));
        for row in rows {
            gathered.hold(key, Ok(Some(row)));
        }
        let assembled = every_entity(gathered.assemble(&names)).expect("the rows assemble");
        assert_eq!(
            assembled.iter().map(|entity| entity.retrieved.state.as_ref()).collect::<Vec<_>>(),
            vec![&committed("urn:ngsi-ld:Building:a", 10)]
        );
    }
}
