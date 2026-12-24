//! The two lookups of the registrations a request may reach, and how
//! PostgreSQL plans them: the candidates a forwarded operation may match
//! (clauses 4.3.6 and 5.12), and the proxied registrations a registration's
//! footprint may collide with (clause 4.3.6.3). The second runs in the
//! transaction of the write that may make the claim, which begins under the
//! same planning.
//!
//! Every shape of either statement reads its candidates through an index
//! whatever values it binds, and among 10 000 registrations the generic plan
//! of each takes the path of the plan made with its values or a cheaper one,
//! so each keeps one generic plan per connection. Left to the plan cache, a
//! plan made with the values counts the elements of a bound array where the
//! generic plan counts ten, so the generic plan of a lookup by identifier
//! looks nearly three times dearer than the same plan made with its values,
//! and every connection plans it again at every execution. A lookup reads the
//! few rows its indexes find, so no parallel worker would speed it.

use crate::csource_registration::registration_statements::proxied_mode;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::csr::expanded_entity_specification::ExpandedEntitySpecification;
use andromeda_postgresql_context_query::csr::{
    coverage::Coverage,
    expiry_predicate::not_expired,
    forwarding_preselect::forwarding_preselect,
    registration_select::registration_select,
};
use andromeda_postgresql_schema::csr::Csr;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use andromeda_registration::store::preselect::RegistrationPreselect;
use chrono::{DateTime, Utc};
use sea_query::{Expr, ExprTrait, Order, SelectStatement};
use std::slice::from_ref;

/// How both lookups are planned: once per connection without their values,
/// and without parallel workers.
pub(super) const REGISTRATION_LOOKUP_PLANNING: StatementPlanning = StatementPlanning::GenericSerial;

/// A lookup of candidate registrations, and how PostgreSQL plans it.
pub(super) struct RegistrationLookup {
    /// The statement, selecting the registrations with their information
    /// rows, oldest first.
    pub(super) select: SelectStatement,
    /// How PostgreSQL plans and runs `select`.
    pub(super) planning: StatementPlanning,
}

impl RegistrationLookup {
    /// The unexpired registrations `preselect` keeps (clauses 5.9.2.4,
    /// 5.10.2.4, 5.12), a superset decided by the caller.
    pub(super) fn matching(preselect: &RegistrationPreselect<'_>) -> RegistrationLookup {
        RegistrationLookup {
            select: forwarding_preselect(preselect.entities, preselect.geo),
            planning: REGISTRATION_LOOKUP_PLANNING,
        }
    }

    /// The identifiers of the registrations [`RegistrationLookup::matching`]
    /// reads, in their order, without those last modified before
    /// `modified_since`.
    pub(super) fn identifiers_matching(preselect: &RegistrationPreselect<'_>, modified_since: Option<DateTime<Utc>>) -> RegistrationLookup {
        let RegistrationLookup { mut select, planning } = RegistrationLookup::matching(preselect);
        select
            .clear_selects()
            .column((Csr::Table, Csr::Id))
            .clear_order_by()
            .order_by((Csr::Table, Csr::Id), Order::Asc)
            .and_where_option(modified_since.map(|since| Expr::col((Csr::Table, Csr::ModifiedAt)).gte(since)));
        RegistrationLookup { select, planning }
    }
}

/// The unexpired proxied registrations that may collide with an `(entity,
/// attributes)` footprint (clauses 4.3.6.3, 5.9.2.4), a superset decided by
/// the caller.
pub(super) fn overlap_select(entity_id: Option<&Identifier>, attributes: &[AttributeName]) -> SelectStatement {
    let mut select = registration_select();
    select.cond_where(not_expired());
    select.and_where(proxied_mode());
    // A row declaring one of the attributes, or none at all, covers them: the
    // clause 4.3.6.3 overlap, where a whole-entity registration covers every
    // attribute. The typed residual in registration policy decides.
    let coverage = Coverage {
        entities: ExpandedEntitySpecification {
            ids: entity_id.map_or(&[], from_ref),
            ..ExpandedEntitySpecification::default()
        },
        attributes,
    };
    if let Some(covered) = coverage.predicate() {
        select.and_where(covered);
    }
    select.order_by(Csr::CreatedAt, Order::Asc);
    select
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::registration_lookup::{RegistrationLookup, overlap_select};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_ngsi_ld_query::{csr::expanded_entity_specification::ExpandedEntitySpecification, type_selection::TypeSelection};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use andromeda_registration::store::preselect::RegistrationPreselect;
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;

    fn vehicle() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
    }

    fn speed() -> AttributeName {
        "https://example.org/speed".parse().expect("a valid attribute name")
    }

    #[test]
    fn the_lookup_of_a_forwarded_operation_is_planned_once_per_connection_and_runs_serially() {
        let vehicles = TypeSelection::single(IriBuf::new("https://example.org/Vehicle".to_owned()).expect("a valid IRI").into());
        let ids = [vehicle()];
        let by_type = [ExpandedEntitySpecification {
            entity_type: Some(&vehicles),
            ..ExpandedEntitySpecification::default()
        }];
        let by_id = [ExpandedEntitySpecification {
            ids: &ids,
            ..ExpandedEntitySpecification::default()
        }];
        for entities in [&by_type[..], &by_id[..], &by_id[..0]] {
            let lookup = RegistrationLookup::matching(&RegistrationPreselect { entities, geo: None });
            assert_eq!(lookup.planning, StatementPlanning::GenericSerial);
        }
    }

    /// The rows are the ones a forwarded operation reads, through the same
    /// indexes, so a registration is found by both or by neither.
    #[test]
    fn the_identifiers_a_lookup_finds_are_read_without_the_registrations() {
        let vehicles = TypeSelection::single(IriBuf::new("https://example.org/Vehicle".to_owned()).expect("a valid IRI").into());
        let by_type = [ExpandedEntitySpecification {
            entity_type: Some(&vehicles),
            ..ExpandedEntitySpecification::default()
        }];
        let preselect = RegistrationPreselect { entities: &by_type, geo: None };
        assert_statement_snapshot!(
            "registration-lookup-the-identifiers-a-lookup-finds-are-read-without-the-registrations",
            RegistrationLookup::identifiers_matching(&preselect, None).select
        );
        let since = "2026-12-24T03:00:00Z".parse().expect("an instant");
        assert_statement_snapshot!(
            "registration-lookup-the-identifiers-a-lookup-finds-can-be-those-of-registrations-modified-since",
            RegistrationLookup::identifiers_matching(&preselect, Some(since)).select
        );
    }

    /// Clause 4.3.6.3: a proxied registration covers the footprint when one
    /// of its rows names the entity and declares the attribute or no
    /// attribute at all.
    #[test]
    fn the_overlap_lookup_reads_the_unexpired_proxied_registrations_covering_the_footprint() {
        let entity = vehicle();
        assert_statement_snapshot!(
            "registration-lookup-the-overlap-lookup-reads-the-unexpired-proxied-registrations-covering-the-footprint",
            overlap_select(Some(&entity), &[speed()])
        );
    }
}
