//! The entities a query's Relationships name that context sources may be asked
//! for (clauses 4.3.6.7 and 4.5.23.1).

use crate::{
    entity_conditions::{GeoFilter, QFilter, build_entity_conditions},
    entity_relations::EntityRelations,
    passed_over_planning::listing_planning,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::{entity::compiled::CompiledEntityQuery, filter::compiled_filter::CompiledFilter};
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_query::{
    error::RenderError,
    geo_reference::ReferenceReading,
    q_predicate::linked_target::{TargetPage, linked_targets, selected_keys},
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;

/// The statement listing the entities a chain of Relationships names.
pub struct LinkedTargetsQuery {
    /// The statement.
    pub select: SelectStatement,
    /// How PostgreSQL may plan it: any plan the plan cache chooses, or with its
    /// bound values where it passes over entities or lists some by their
    /// identifiers.
    pub planning: StatementPlanning,
}

/// Builds the statement listing `page` of the entities the last Relationship of
/// `chain` names in the branch `target`, as [`linked_targets`] reads them.
/// `None` for an empty chain.
///
/// They are read from the entities `query` selects as far as an entity's own
/// state decides it, by every filter but the conjuncts of its `q` that follow a
/// Relationship: an entity that fails one of the others is in no answer,
/// whatever its Relationships reach.
///
/// # Errors
///
/// Fails as rendering the query's filter fails: a reference geometry with no
/// EWKB spelling, or a query-language rule a renderer decides first.
pub fn build_linked_targets(
    target: &ContextTarget,
    query: &CompiledEntityQuery,
    chain: &[AttributeNameKey],
    page: TargetPage<'_>,
    names: &QueryNames,
) -> Result<Option<LinkedTargetsQuery>, RenderError> {
    let planning = listing_planning(StatementPlanning::Cached, &page);
    let mut selected_by = query.clone(); // clone: the compilation is shared by every read of the query
    selected_by.selection.q = query.selection.q.as_ref().and_then(CompiledFilter::without_hops);
    let schema = schema_iden(target);
    let relations = EntityRelations::for_count(&selected_by, &names.types, schema.as_ref());
    let rows = relations.rows(schema.clone(), selected_by.selection.standing); // clone: the rows carry the branch the statement reads
    let conditions = build_entity_conditions(
        &selected_by,
        names,
        &rows,
        &relations.source,
        QFilter::Whole,
        GeoFilter::Matched,
        ReferenceReading::under(planning),
    )?;
    let mut selected = selected_keys(&rows);
    relations.apply_from(&mut selected, schema.as_ref(), selected_by.selection.standing);
    selected.cond_where(conditions);
    Ok(linked_targets(selected, chain, &rows, page).map(|select| LinkedTargetsQuery { select, planning }))
}

#[cfg(test)]
mod tests {
    use crate::linked_targets::build_linked_targets;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::{
        entity::compiled::CompiledEntityQuery,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching, listed_holders::ListedHolders},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
    };
    use andromeda_postgresql_query::{q_predicate::linked_target::TargetPage, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use sea_query::{PostgresQueryBuilder, SelectStatement};

    /// The first page of the targets of `room`, for a query on `q` and the
    /// scope `/Madrid`.
    fn listed(q: &str) -> SelectStatement {
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("level", 12), ("room", 14), ("temperature", 15)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            ..QueryNames::default()
        };
        let q = EXAMPLE_NAMESPACE
            .expanded(q.parse::<Filter<Written>>().expect("valid q"))
            .expect("the names expand");
        let mut query = CompiledEntityQuery::builder().selection(EntitySelection::builder().build()).build();
        query.selection.q = Some(CompiledFilter::new(q, LanguageMatching::TagEquality));
        query.selection.scope_q = Some("/Madrid".parse().expect("a scope query"));
        let page = TargetPage {
            holders: ListedHolders::SourcesAlone,
            uncovered: &[],
            unsupplemented: &[],
            from: None,
            at_most: 11,
        };
        build_linked_targets(&ContextTarget::Live, &query, &[AttributeNameKey::from(14)], page, &names)
            .expect("the filters render")
            .expect("a chain of one")
            .select
    }

    /// An entity that fails a conjunct without a hop, or the Scope query, is in
    /// no answer, so what it links to is not listed.
    #[test]
    fn the_targets_are_read_from_the_entities_the_rest_of_the_query_selects() {
        assert_statement_snapshot!(
            "linked-targets-the-targets-are-read-from-the-entities-the-rest-of-the-query-selects",
            listed("level==1;room{temperature}>30")
        );
    }

    /// A disjunction one of whose arms follows a Relationship is decided only
    /// once the targets are known, so it leaves nothing out.
    #[test]
    fn a_disjunction_holding_a_hop_leaves_no_entity_out() {
        let statement = |q: &str| listed(q).to_string(PostgresQueryBuilder);
        pretty_assertions::assert_eq!(statement("level==1|room{temperature}>30"), statement("room{temperature}>30"));
    }
}
