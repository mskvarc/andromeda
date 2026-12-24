//! The index path of a Linked Entity hop (clause 4.9 `rel{attr}`): the
//! Entities whose Relationship names a linked entity the inner term keeps.
//!
//! As a filter, a hop probes each Entity's Relationship instances outward to
//! the entities they name, so its cost follows the selection. The inner term
//! is a test its own index answers, and an index over the object reaches the
//! instances naming each entity it keeps, so read inward the candidates cost
//! the linked matches and the instances naming them. Each candidate is a match
//! as it is read.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        instance_scan::InstanceScan,
        keyed_branches::union_of,
        projection::linked_condition,
        resolved_filter::{ResolvedHop, ResolvedTerm},
        traversal::LinkedHop,
    },
};
use andromeda_ngsi_ld_query::filter::reading::{term_reading::Test, value_test::Polarity};
use sea_query::{Condition, ExprTrait, SelectStatement};

/// The hop `term` is read inward across: its one hop, `None` unless `term`
/// crosses one hop and its test is one an index can enumerate.
///
/// A complement (`!=`, `!~=`) holds for an entity none of whose values pass
/// the test, which no index of values enumerates, and a further hop is itself
/// a probe outward from every entity, so either would read every entity of
/// the tenant before the first candidate. A linked entity whose annotated
/// Relationship names an entity a context source holds is found by no index of
/// this path.
pub(crate) const fn inward_hop<'t>(term: &'t ResolvedTerm<'_>) -> Option<&'t ResolvedHop<'t>> {
    let [hop] = term.hops() else {
        return None;
    };
    match term.term().test() {
        Test::Exists => Some(hop),
        Test::Value(value) => match value.polarity() {
            Polarity::Asserted => Some(hop),
            Polarity::Complement => None,
        },
        Test::Names(_) => None,
    }
}

/// `SELECT "entity_key"` over the Entities whose standing Relationship
/// instance named by `hop`, the hop [`inward_hop`] reads `term` across, names
/// a linked entity `term` keeps.
///
/// The linked entities are those `term` keeps, read as the filter compiles
/// it, or, when `linked_keys` offers the keys of every entity whose attribute
/// may pass the inner term, those among the keys that pass it, each tested by
/// its key. A pattern's own read offers them: compiled as the filter compiles
/// it, its readings form one disjunction that no index answers whole, so
/// every instance of the inner attribute would be read.
pub(crate) fn hop_candidates(
    term: &ResolvedTerm<'_>,
    hop: &ResolvedHop<'_>,
    rows: &EntityRowRefs,
    linked_keys: Option<SelectStatement>,
) -> Option<SelectStatement> {
    let linked = LinkedHop::at_depth(1);
    let inner_rows = linked.inner_rows(rows);
    let inner_condition = match linked_keys {
        None => linked_condition(term, &InstanceScan::Current(&inner_rows), 1, None),
        Some(keys) => {
            Condition::all()
                .add(inner_rows.entity_key_column().in_subquery(keys))
                .add(linked_condition(term, &InstanceScan::Walked(&inner_rows), 1, None))
        }
    };
    union_of(linked.linking_branches(hop.relationship(), hop.guard(), rows, inner_condition))
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        q_predicate::{
            keyed_hop::{hop_candidates, inward_hop},
            lowered_filter::term_of,
            resolved_filter::ResolvedTerm,
        },
        query_names::QueryNames,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, IntoIden, SelectStatement};

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("hasTrip", 34), ("headSign", 28), ("hasRoute", 26)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            types: ResolvedNames::from_pairs(
                [("Trip", 10), ("Bus", 12)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), EntityTypeNameKey::from(key))),
            ),
            ..QueryNames::default()
        }
    }

    fn candidates_in(q: &str, rows: &EntityRowRefs) -> Option<SelectStatement> {
        let term = term_of(q);
        ResolvedTerm::of(&term, &names()).and_then(|resolved| inward_hop(&resolved).and_then(|hop| hop_candidates(&resolved, hop, rows, None)))
    }

    fn candidates(q: &str) -> Option<SelectStatement> {
        candidates_in(q, &EntityRowRefs::unaliased(None))
    }

    const HOP: &str = r#""https://example.com/hasTrip"{"https://example.com/headSign"}=="Vajnory""#;

    #[test]
    fn a_hop_reads_the_instances_naming_the_linked_entities_its_inner_term_keeps() {
        let statement = candidates(HOP).expect("keyed");
        assert_statement_snapshot!("keyed-hop-a-hop-reads-the-instances-naming-the-linked-entities-its-inner-term-keeps", statement);
    }

    /// Clause 4.22: a past-due Relationship instance links nothing, and only
    /// a `Relationship` or a `ListRelationship` holds objects.
    #[test]
    fn each_branch_keeps_the_standing_relationship_instances_and_the_inner_term() {
        let statement = candidates(HOP).expect("keyed");
        assert_statement_snapshot!("keyed-hop-each-branch-keeps-the-standing-relationship-instances-and-the-inner-term", statement);
    }

    #[test]
    fn a_type_guard_reads_the_linked_entitys_search_row_in_each_branch() {
        let statement =
            candidates(r#""https://example.com/hasTrip"{"https://example.com/Trip","https://example.com/Bus":"https://example.com/headSign"}=="Vajnory""#)
                .expect("keyed");
        assert_statement_snapshot!("keyed-hop-a-type-guard-reads-the-linked-entitys-search-row-in-each-branch", statement);
    }

    #[test]
    fn the_linked_entities_are_read_in_the_branch_schema_of_the_statement() {
        let rows = EntityRowRefs::unaliased(Some(Alias::new("snapshot_1").into_iden()));
        let statement = candidates_in(HOP, &rows).expect("keyed");
        assert_statement_snapshot!("keyed-hop-the-linked-entities-are-read-in-the-branch-schema-of-the-statement", statement);
    }

    #[test]
    fn a_positive_inner_term_of_any_operator_is_keyed() {
        for q in [
            r#""https://example.com/hasTrip"{"https://example.com/headSign"}"#,
            r#""https://example.com/hasTrip"{"https://example.com/headSign"}>3"#,
            r#""https://example.com/hasTrip"{"https://example.com/headSign"}~="Vaj.*""#,
        ] {
            assert!(candidates(q).is_some(), "{q}");
        }
    }

    #[test]
    fn a_negated_inner_term_or_a_further_hop_is_not_keyed() {
        for q in [
            r#""https://example.com/hasTrip"{"https://example.com/headSign"}!="Vajnory""#,
            r#""https://example.com/hasTrip"{"https://example.com/headSign"}!~="Vaj.*""#,
            r#""https://example.com/hasTrip"{"https://example.com/hasRoute"{"https://example.com/headSign"}}=="Vajnory""#,
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }

    #[test]
    fn a_hop_through_an_unrecorded_relationship_or_a_local_term_is_not_keyed() {
        for q in [
            r#""https://example.com/never-written"{"https://example.com/headSign"}=="Vajnory""#,
            r#""https://example.com/headSign"=="Vajnory""#,
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }
}
