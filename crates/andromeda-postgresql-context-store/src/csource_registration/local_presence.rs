//! Asking the tenant's live Entities a registration admission question inside
//! a registration write (clauses 5.9.2.4 and 5.9.3.4).
//!
//! A write that may make a proxied claim asks once it holds the tenant's claim
//! lock, which no distributed Entity write commits its local part beside. It
//! asks on the connection its transaction holds: the names the question reads
//! are resolved there and the identifier query runs there. The Entity writes
//! queued on the lock each hold a connection of the pool, so a second
//! connection could be one of theirs, and the write never asks for one.

use crate::{context_space::resolve_live_target, entity::compiled_query::query_names_on, error::ContextStoreError};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::{entity::compiled::CompiledEntityQuery, page_window::PageWindow};
use andromeda_postgresql_context_query::entity::build_ids_query;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_registration::store::entity_presence::EntityPresence;
use sqlx::PgConnection;

/// Whether an Entity of the live branch answers `question`, read in the
/// transaction open on `connection`, its names resolved there through
/// `attribute_names` and `entity_type_names`.
///
/// One identifier answers whether any Entity is present.
///
/// # Errors
///
/// Returns [`ContextStoreError`] when a name cannot be resolved, the query
/// cannot be rendered, or the read fails.
pub(super) async fn local_presence(
    connection: &mut PgConnection,
    question: &CompiledEntityQuery,
    attribute_names: &dyn NameLookup<AttributeName>,
    entity_type_names: &dyn NameLookup<EntityTypeName>,
) -> Result<EntityPresence, ContextStoreError> {
    let names = query_names_on(&mut *connection, question, attribute_names, entity_type_names).await?;
    let statement = build_ids_query(&resolve_live_target(), question, &PageWindow::offset(1, 0), &names)?;
    let held = statement.select.to_query().fetch_optional(&mut *connection).await?;
    Ok(match held {
        Some(_) => EntityPresence::Present,
        None => EntityPresence::Absent,
    })
}
