//! The exclusive and redirect registrations that may claim what a local write
//! stores, read in the write's own transaction (clause 4.3.6.3).
//!
//! The write holds the claim lock shared while it reads them, so none of them
//! changes until it commits. The read is the preselect a write's registrations
//! are chosen by, over the identifiers of the Entities the write stores and
//! narrowed to exclusive and redirect registrations: a superset that the
//! model's match decides, holding every registration that registers one of the
//! identifiers, a pattern or a type alone.

use crate::{
    csource_registration::{registration_read::stored_registrations_on, registration_statements::proxied_mode},
    error::ContextStoreError,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::csr::expanded_entity_specification::ExpandedEntitySpecification;
use andromeda_postgresql_context_query::csr::forwarding_preselect::forwarding_preselect;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::SelectStatement;
use sqlx::PgConnection;
use std::slice::from_ref;

/// The statement reading the unexpired exclusive and redirect registrations
/// whose `information` may cover an Entity identified by one of `ids`, which
/// is not empty.
fn proxied_select(ids: &[Identifier]) -> SelectStatement {
    let entities = ExpandedEntitySpecification {
        ids,
        ..ExpandedEntitySpecification::default()
    };
    let mut select = forwarding_preselect(from_ref(&entities), None);
    select.and_where(proxied_mode());
    select
}

/// The unexpired exclusive and redirect registrations whose `information` may
/// cover an Entity identified by one of `ids`, read in the transaction open on
/// `connection`, their names looked up in `attribute_names` on that
/// connection: none when `ids` is empty.
///
/// # Errors
///
/// Returns the [`ContextStoreError`] of a read that failed, or of a
/// registration row that does not read back as a registration.
pub async fn proxied_registrations_on(
    connection: &mut PgConnection,
    attribute_names: &dyn NameLookup<AttributeName>,
    ids: &[Identifier],
) -> Result<Vec<ContextSourceRegistration>, ContextStoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = proxied_select(ids).to_query().fetch_all(&mut *connection).await?;
    stored_registrations_on(connection, attribute_names, &rows).await
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::proxied_claims::proxied_select;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// Every unexpired exclusive or redirect registration that may cover one
    /// of the identifiers is read, by identifier, pattern or type alone.
    #[test]
    fn the_read_takes_the_unexpired_proxied_registrations_that_may_cover_the_identifiers() {
        let ids: Vec<Identifier> = ["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]
            .iter()
            .map(|id| id.parse().expect("a valid identifier"))
            .collect();
        assert_statement_snapshot!(
            "proxied-claims-the-read-takes-the-unexpired-proxied-registrations-that-may-cover-the-identifiers",
            proxied_select(&ids)
        );
    }
}
