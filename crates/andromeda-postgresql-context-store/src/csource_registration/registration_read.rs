//! The read side of the registration persistence port.
//!
//! Every read selects the registration rows it returns with their
//! `registration_information` rows on them, in one statement and so one
//! snapshot, and assembles each registration's `information` from those rows
//! with the names behind their keys looked up once per read. A discovery page
//! and its total are two statements, which one REPEATABLE READ transaction
//! keeps on one snapshot.
//!
//! A write looks registrations up as much as a read request does, so the
//! lookups run on the whole pool's lane, as every read a write makes does, and
//! never wait on the read share.

use crate::{
    csource_registration::{
        information_read::RegistrationInformationRows,
        mapper::row_to_csr,
        registration_lookup::RegistrationLookup,
        registration_store::{PostgresRegistrationStore, registration_count},
        stored_registration_error::StoredRegistrationError,
    },
    error::ContextStoreError,
    store_fault::persistence_error,
    store_invariant::StoreInvariant,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::{csr::compiled::CompiledCsrQuery, page_window::PageWindow};
use andromeda_postgresql_context_query::csr::{expiry_predicate::not_expired, registration_select::registration_select, statement as csr_sql};
use andromeda_postgresql_name_dictionary::name_lookup::{NameLookup, NameLookupError};
use andromeda_postgresql_pool::{idle_checkout::read_idle, pool_share::PoolLane};
use andromeda_postgresql_schema::csr::Csr;
use andromeda_postgresql_seaquery::{
    aggregate::count_all,
    literal::int_literal,
    statement::Statement,
    transaction::{Isolation, TransactionStart},
};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_registration::{
    error::RegistrationError,
    store::{page::RegistrationPage, preselect::RegistrationPreselect},
};
use chrono::{DateTime, Utc};
use sea_query::{Expr as SeaExpr, ExprTrait, Iden, Order, Query, SelectStatement};
use sqlx::{PgConnection, Row, postgres::PgRow};
use std::{collections::HashMap, hash::BuildHasher, slice::from_ref};

/// The registrations `rows` hold, each with the `information` its
/// information rows assemble to under `names`.
fn assemble<S: BuildHasher>(
    rows: &[PgRow],
    ids: &[Identifier],
    information: &RegistrationInformationRows,
    names: &HashMap<AttributeNameKey, AttributeName, S>,
) -> Result<Vec<ContextSourceRegistration>, ContextStoreError> {
    rows.iter()
        .zip(ids)
        .map(|(row, id)| {
            let assembled = information.information_of(id, names).map_err(StoredRegistrationError::Information)?;
            row_to_csr(row, assembled)
        })
        .collect()
}

/// The `id` of each registration row.
fn identifiers(rows: &[PgRow]) -> Result<Vec<Identifier>, ContextStoreError> {
    let column = Csr::Id.to_string();
    rows.iter()
        .map(|row| {
            let raw: &str = row.try_get(column.as_str())?;
            Ok(raw.parse::<Identifier>().map_err(StoredRegistrationError::Id)?)
        })
        .collect()
}

/// The identifiers and information rows a read's registration rows hold,
/// with the name keys behind them.
struct HeldRegistrations {
    /// The `id` of each row, in row order.
    ids: Vec<Identifier>,
    /// The information rows on the registration rows.
    information: RegistrationInformationRows,
    /// Every attribute name key the information rows hold.
    keys: Vec<AttributeNameKey>,
}

impl HeldRegistrations {
    /// What `rows` hold.
    fn of(rows: &[PgRow]) -> Result<HeldRegistrations, RegistrationError> {
        let ids = identifiers(rows).map_err(|error| persistence_error::<RegistrationError>(error))?;
        let information = RegistrationInformationRows::of(rows).map_err(|error| persistence_error::<RegistrationError>(error))?;
        let keys = information
            .held_keys()
            .map_err(|error| persistence_error::<RegistrationError>(ContextStoreError::from(StoredRegistrationError::Information(error))))?;
        Ok(HeldRegistrations { ids, information, keys })
    }

    /// The registrations `rows` hold under the `names` behind the keys.
    fn assemble(&self, rows: &[PgRow], names: &HashMap<AttributeNameKey, AttributeName>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        assemble(rows, &self.ids, &self.information, names).map_err(|error| persistence_error::<RegistrationError>(error))
    }
}

/// A dictionary read that failed, as the registration port reports it.
fn name_failure(error: NameLookupError) -> RegistrationError {
    persistence_error::<RegistrationError>(ContextStoreError::from(error))
}

/// The registrations `rows` hold, each with the information rows it carries,
/// their names looked up in `attribute_names` through its pool.
pub(super) async fn registrations_of(
    attribute_names: &dyn NameLookup<AttributeName>,
    rows: &[PgRow],
) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    let held = HeldRegistrations::of(rows)?;
    let names = attribute_names.names_of(&held.keys).await.map_err(name_failure)?;
    held.assemble(rows, &names)
}

/// The registrations `rows` hold, read in the transaction still open on
/// `connection`, their names looked up in `attribute_names` on that
/// connection, so the read takes no second connection of the pool while the
/// transaction holds one.
pub(super) async fn registrations_on(
    connection: &mut PgConnection,
    attribute_names: &dyn NameLookup<AttributeName>,
    rows: &[PgRow],
) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    let held = HeldRegistrations::of(rows)?;
    let names = attribute_names.names_of_on(connection, &held.keys).await.map_err(name_failure)?;
    held.assemble(rows, &names)
}

/// The registrations `select` finds, each with its `information`, read on an
/// idle connection of the pool, and once more on a probed one when the idle
/// connection was lost.
async fn read_registrations(store: &PostgresRegistrationStore, select: &SelectStatement) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    let rows = read_idle(&store.pool, |mut connection| async move { select.to_query().fetch_all(&mut *connection).await })
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    registrations_of(store.attribute_names.as_ref(), &rows).await
}

/// The registrations `lookup` finds, each with its `information`, read as its
/// planning asks on the whole pool's lane: on an idle planned session that
/// serves the planning when one is idle, and otherwise on an idle connection
/// of the pool, once more on a probed one when the idle one was lost.
async fn look_up(store: &PostgresRegistrationStore, lookup: &RegistrationLookup) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    let rows = store
        .reads
        .acquire_planned(PoolLane::Whole, lookup.planning)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?
        .fetch(&lookup.select)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    registrations_of(store.attribute_names.as_ref(), &rows).await
}

/// Every registration due at or before `cutoff`, in identifier order, with the
/// shared projection: what the expiry sweep reads and then deletes.
pub(super) fn expired_select(cutoff: DateTime<Utc>) -> SelectStatement {
    let mut select = registration_select();
    select
        .and_where(SeaExpr::col((Csr::Table, Csr::ExpiresAt)).is_not_null())
        .and_where(SeaExpr::col((Csr::Table, Csr::ExpiresAt)).lte(cutoff))
        .order_by((Csr::Table, Csr::Id), Order::Asc);
    select
}

/// The registrations due at or before `cutoff`, read without deleting them.
pub(super) async fn find_expired(store: &PostgresRegistrationStore, cutoff: DateTime<Utc>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    read_registrations(store, &expired_select(cutoff)).await
}

/// Count every registration row, those past their `expiresAt` included.
fn held_select() -> SelectStatement {
    Query::select().expr(count_all()).from(Csr::Table).to_owned()
}

/// How many registration rows the store holds, those past their `expiresAt`
/// that the expiry sweep has not deleted yet included.
pub(super) async fn held(store: &PostgresRegistrationStore) -> Result<u64, ContextStoreError> {
    let (count,): (i64,) = held_select().to_query_as().fetch_one(&store.pool).await?;
    u64::try_from(count).map_err(|_negative| ContextStoreError::from(StoreInvariant::NegativeRegistrationCount { count }))
}

/// Whether a registration with `id` exists.
pub(super) async fn exists(store: &PostgresRegistrationStore, id: &Identifier) -> Result<bool, RegistrationError> {
    let inner = Query::select()
        .expr(int_literal(1))
        .from(Csr::Table)
        .and_where(SeaExpr::col(Csr::Id).eq(id.as_str()))
        .to_owned();
    let statement = &Query::select().expr(SeaExpr::exists(inner)).to_owned();
    let row: (bool,) = read_idle(&store.pool, |mut connection| async move {
        statement.to_query_as().fetch_one(&mut *connection).await
    })
    .await
    .map_err(|error| persistence_error::<RegistrationError>(error))?;
    Ok(row.0)
}

/// Read one registration by identifier.
pub(super) async fn get(store: &PostgresRegistrationStore, id: &Identifier) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
    let mut select = registration_select();
    // Clause 5.9.2.4: an expired registration reads as deleted even before
    // the expiry sweep removes its row.
    select.cond_where(not_expired());
    select.and_where(SeaExpr::col(Csr::Id).eq(id.as_str()));
    Ok(read_registrations(store, &select).await?.pop())
}

/// The registration `id` as the transaction on `connection` holds it: what a
/// write in that transaction has just left, whoever commits after it.
///
/// `names` are the names behind the keys the write interned, some of them
/// minted in this transaction and so invisible to a dictionary read outside
/// it.
pub(super) async fn written(
    connection: &mut PgConnection,
    id: &Identifier,
    names: &HashMap<AttributeNameKey, AttributeName>,
) -> Result<ContextSourceRegistration, RegistrationError> {
    let mut select = registration_select();
    select.and_where(SeaExpr::col(Csr::Id).eq(id.as_str()));
    let row = select
        .to_query()
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let information = RegistrationInformationRows::of(from_ref(&row)).map_err(|error| persistence_error::<RegistrationError>(error))?;
    let assembled = information
        .information_of(id, names)
        .map_err(|error| persistence_error::<RegistrationError>(ContextStoreError::from(StoredRegistrationError::Information(error))))?;
    row_to_csr(&row, assembled).map_err(|error| persistence_error::<RegistrationError>(error))
}

/// Run a compiled discovery query: the page `window` selects, ascending by
/// identifier, and the total (clause 5.10.2).
pub(super) async fn query_compiled(
    store: &PostgresRegistrationStore,
    compiled: &CompiledCsrQuery,
    window: &PageWindow,
) -> Result<RegistrationPage, RegistrationError> {
    let built = &csr_sql::build_csr_query(compiled, window).map_err(|error| persistence_error::<RegistrationError>(error))?;
    // The total counts the snapshot the page is read from, so both statements
    // run in one REPEATABLE READ transaction.
    let snapshot = &TransactionStart::at(Isolation::RepeatableRead);
    let (total, rows) = read_idle(&store.pool, |mut connection| async move {
        let mut transaction = snapshot.begin_on(&mut connection).await?;
        let (total,): (i64,) = built.count.to_query_as().fetch_one(&mut *transaction).await?;
        let rows = built.select.to_query().fetch_all(&mut *transaction).await?;
        transaction.commit().await?;
        Ok((total, rows))
    })
    .await
    .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let mut csrs = registrations_of(store.attribute_names.as_ref(), &rows).await?;
    // Clause 5.5.9.1: a backward or from-end keyset page was read descending so
    // a single `id` index scan could serve it; it is reversed here to the
    // ascending order the client sees on every page.
    built.read_order.present(&mut csrs);
    let csrs = csrs;
    Ok(RegistrationPage {
        registrations: csrs,
        total: registration_count(total)?,
    })
}

/// The unexpired registrations `preselect` keeps (clauses 5.9.2.4, 5.10.2.4, 5.12), a superset decided by the caller.
pub(super) async fn find_matching(
    store: &PostgresRegistrationStore,
    preselect: &RegistrationPreselect<'_>,
) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    look_up(store, &RegistrationLookup::matching(preselect)).await
}

/// The unexpired proxied registrations that may collide with an `(entity, attributes)` footprint (clauses 4.3.6.3, 5.9.2.4), a superset decided by the caller.
pub(super) async fn find_overlapping(
    store: &PostgresRegistrationStore,
    entity_id: Option<&Identifier>,
    attributes: &[AttributeName],
) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    look_up(store, &RegistrationLookup::overlapping(entity_id, attributes)).await
}

/// One keyset page of unexpired registrations, ordered by identifier.
pub(super) async fn find_all_active(
    store: &PostgresRegistrationStore,
    after: Option<&Identifier>,
    limit: u32,
) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
    let mut select = registration_select();
    select.cond_where(not_expired());
    if let Some(after_id) = after {
        select.and_where(SeaExpr::col(Csr::Id).gt(after_id.as_str()));
    }
    select.order_by(Csr::Id, Order::Asc).limit(u64::from(limit));
    read_registrations(store, &select).await
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::registration_read::held_select;
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    /// The count a census opens with includes the rows past their
    /// `expiresAt`, since the sweep's deletions are taken away from it.
    #[test]
    fn the_held_count_reads_every_registration_row() {
        assert_eq!(
            held_select().to_string(PostgresQueryBuilder),
            r#"SELECT COUNT(*) FROM "context_source_registrations""#
        );
    }
}
