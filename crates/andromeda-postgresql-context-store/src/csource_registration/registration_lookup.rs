//! The two lookups of the registrations a request may reach, and how
//! PostgreSQL plans them: the candidates a forwarded operation may match
//! (clauses 4.3.6 and 5.12), and the proxied registrations a registration's
//! footprint may collide with (clause 4.3.6.3).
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
use sea_query::{Order, SelectStatement};
use std::slice::from_ref;

/// How both lookups are planned: once per connection without their values,
/// and without parallel workers.
const REGISTRATION_LOOKUP_PLANNING: StatementPlanning = StatementPlanning::GenericSerial;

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

    /// The unexpired proxied registrations that may collide with an
    /// `(entity, attributes)` footprint (clauses 4.3.6.3, 5.9.2.4), a superset
    /// decided by the caller.
    pub(super) fn overlapping(entity_id: Option<&Identifier>, attributes: &[AttributeName]) -> RegistrationLookup {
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
        RegistrationLookup {
            select,
            planning: REGISTRATION_LOOKUP_PLANNING,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::registration_lookup::RegistrationLookup;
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

    #[test]
    fn the_overlap_lookup_of_a_proxied_registration_is_planned_once_per_connection_and_runs_serially() {
        let attributes = [speed()];
        let entity = vehicle();
        for (entity_id, attributes) in [(Some(&entity), &attributes[..]), (Some(&entity), &attributes[..0]), (None, &attributes[..])] {
            assert_eq!(
                RegistrationLookup::overlapping(entity_id, attributes).planning,
                StatementPlanning::GenericSerial
            );
        }
    }

    /// Clause 4.3.6.3: a proxied registration covers the footprint when one
    /// of its rows names the entity and declares the attribute or no
    /// attribute at all.
    #[test]
    fn the_overlap_lookup_reads_the_unexpired_proxied_registrations_covering_the_footprint() {
        let entity = vehicle();
        assert_statement_snapshot!(
            "registration-lookup-the-overlap-lookup-reads-the-unexpired-proxied-registrations-covering-the-footprint",
            RegistrationLookup::overlapping(Some(&entity), &[speed()]).select
        );
    }
}
