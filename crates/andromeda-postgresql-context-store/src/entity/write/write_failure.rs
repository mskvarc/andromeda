//! The typed failure an entity write statement's refusal is.
//!
//! The insert and the update are set-based statements, so a check constraint
//! that refuses one row fails the whole statement and names no row. The two
//! constraints whose refusal a caller acts on are lifted into typed failures
//! by their names: the entity types check, which the write path's own check
//! should have caught first, and the ordinal ceiling, which a write restating
//! every row at its written position clears.

use crate::{
    current_attribute::placement::ORDINAL_CEILING_CONSTRAINT,
    entity::types_present::{ENTITY_TYPES_PRESENT_CONSTRAINT, EntityTypesMissing},
    error::ContextStoreError,
};

/// The failure an entity write statement's `error` is: the typed failure of
/// the constraint that refused the write where a caller acts on it, the
/// statement's own failure otherwise.
#[must_use]
pub(crate) fn entity_write_failure(error: sqlx::Error) -> ContextStoreError {
    let constraint = if let sqlx::Error::Database(database) = &error {
        database.constraint()
    } else {
        None
    };
    match constraint {
        Some(ENTITY_TYPES_PRESENT_CONSTRAINT) => EntityTypesMissing::ConstraintViolated.into(),
        Some(ORDINAL_CEILING_CONSTRAINT) => ContextStoreError::OrdinalsExhausted,
        Some(_) | None => ContextStoreError::from(error),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{types_present::EntityTypesMissing, write::write_failure::entity_write_failure},
        error::ContextStoreError,
    };
    use andromeda_postgresql_pool::fake_database_error::FakeDatabaseError;

    #[test]
    fn a_violated_ordinal_ceiling_is_reported_as_exhausted_ordinals() {
        let refused = FakeDatabaseError::new("new row violates check constraint", "23514")
            .with_constraint("chk_ca_ordinal_ceiling")
            .into_sqlx();
        assert!(matches!(entity_write_failure(refused), ContextStoreError::OrdinalsExhausted));
    }

    /// The write path names every typeless entity before a statement runs, so
    /// the constraint refusing a row is the anonymous violation.
    #[test]
    fn a_violated_entity_types_check_is_reported_as_the_anonymous_violation() {
        let refused = FakeDatabaseError::new("new row violates check constraint", "23514")
            .with_constraint("chk_entity_search_entity_type_name_keys_present")
            .into_sqlx();
        assert!(matches!(
            entity_write_failure(refused),
            ContextStoreError::EntityTypes(EntityTypesMissing::ConstraintViolated)
        ));
    }

    #[test]
    fn another_constraint_stays_the_statements_own_failure() {
        let refused = FakeDatabaseError::new("new row violates check constraint", "23514")
            .with_constraint("chk_ca_ordinal_non_negative")
            .into_sqlx();
        assert!(matches!(entity_write_failure(refused), ContextStoreError::Database(_)));
    }
}
