//! Holding one registration for its update: the row lock an update takes, and
//! the read of the registration it then merges its Fragment into.
//!
//! The lock is taken in a statement of its own, which only locks. A statement
//! that waited for the lock reads the registration row as the write before it
//! left it, but every other row it reads, the information rows among them, as
//! they stood when it began to wait. The registration is read in the next
//! statement, which at READ COMMITTED takes a snapshot of its own once the
//! write before it has ended. The lock is the one an `UPDATE` of a row's other
//! columns takes, so it queues behind another update or a deletion of the
//! registration and keeps no reference to the row from being inserted.

use crate::{
    csource_registration::registration_read::{live_registration, registrations_on},
    store_fault::persistence_error,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_postgresql_context_query::csr::registration_select::registration_select;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_schema::csr::Csr;
use andromeda_postgresql_seaquery::{literal::int_literal, statement::Statement};
use andromeda_registration::error::RegistrationError;
use sea_query::{LockType, Query, SelectStatement};
use sqlx::PgConnection;

/// The statement that locks the unexpired registration `id`, answering a row
/// when there is one.
fn hold_select(id: &Identifier) -> SelectStatement {
    let mut select = Query::select();
    select.expr(int_literal(1)).from(Csr::Table).cond_where(live_registration(id));
    select.lock(LockType::NoKeyUpdate);
    select
}

/// The unexpired registration `id`, locked in the transaction open on
/// `connection` and read after every write of it committed before, its names
/// looked up in `attribute_names` on that connection: `None` when there is
/// none.
pub(super) async fn hold(
    connection: &mut PgConnection,
    attribute_names: &dyn NameLookup<AttributeName>,
    id: &Identifier,
) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
    let held = hold_select(id)
        .to_query()
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    if held.is_none() {
        return Ok(None);
    }
    let mut select = registration_select();
    select.cond_where(live_registration(id));
    let rows = select
        .to_query()
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    Ok(registrations_on(connection, attribute_names, &rows).await?.pop())
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::registration_hold::hold_select;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// The row is locked as an update of its other columns locks it, and only
    /// while the registration has not expired, as a read finds it.
    #[test]
    fn the_hold_locks_the_unexpired_registration_row_as_an_update_does() {
        let id: Identifier = "urn:ngsi-ld:ContextSourceRegistration:held".parse().expect("a valid identifier");
        assert_statement_snapshot!(
            "registration-hold-the-hold-locks-the-unexpired-registration-row-as-an-update-does",
            hold_select(&id)
        );
    }
}
