//! The entity selectors of a query (clause 5.2.33) as a filter on the rows the
//! statement is driven by.
//!
//! The selectors are unioned, `(sel1) OR (sel2) OR ...`, and each selector ANDs
//! its own `id`, `idPattern` and type. How the type is tested depends on what
//! drives the statement. Driven by `entities`, it is a containment test on the
//! search row. Driven by the type-membership walk of the selectors' own types,
//! the walk has already selected exactly the union of those types, so a
//! selector with nothing but a type adds nothing; a lone selector keeps only
//! its pattern; and several selectors that pair a type with a pattern keep
//! each pairing as key probes of the membership relation, since the walk alone
//! cannot tell which pattern goes with which type.

use crate::entity_relations::RowSource;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    identifier_axis::IdentifierAxis,
    name_stage::Expanded,
    type_selection::TypeSelection,
};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    operator::{PatternIndexes, pattern as pattern_predicate},
    type_membership::membership,
    type_predicate::condition as type_condition,
};
use andromeda_postgresql_schema::{
    current::{Entities, EntitySearch},
    type_membership::MembershipSide,
};
use andromeda_postgresql_seaquery::pg_array::is_any_of;
use andromeda_postgresql_stored_form::memberships::Memberships;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use sea_query::Condition;

/// How a selector's type is tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeTest {
    /// A containment test on the search row's type keys.
    SearchRow,
    /// Key probes of the membership relation for the Entity's identifier.
    MembershipProbe,
    /// Nothing: the walk driving the statement selected the type already.
    Walked,
}

/// The selectors of `selection` as a filter, or `None` when they place no
/// constraint on the rows `source` yields.
///
/// A union that contains an unconstrained selector places no constraint, so it
/// is rendered only when every selector constrains, the reading
/// `EntitySelection::selectors_constrain` shares with the temporal path.
#[must_use]
pub fn condition(selection: &EntitySelection, rows: &EntityRowRefs, types: &ResolvedNames<EntityTypeName>, source: &RowSource) -> Option<Condition> {
    if !selection.selectors_constrain() {
        return None;
    }
    let test = match source {
        RowSource::Entities => TypeTest::SearchRow,
        RowSource::TypeMembers { .. } => match selection.selectors.as_slice() {
            selectors if selectors.iter().all(|selector| selector.id_pattern.is_none()) => return None,
            [_] => TypeTest::Walked,
            _ => TypeTest::MembershipProbe,
        },
    };
    Some(
        selection
            .selectors
            .iter()
            .fold(Condition::any(), |union, selector| union.add(selector_condition(rows, selector, types, test))),
    )
}

/// The selectors' types tested on the search row `rows` names, every Entity
/// the selectors select passing it, for a statement that reads search rows
/// before their `entities` rows. `None` when a selector names no type, since
/// its identifier and pattern live on the `entities` row alone.
#[must_use]
pub(crate) fn search_row_types(selection: &EntitySelection, rows: &EntityRowRefs, types: &ResolvedNames<EntityTypeName>) -> Option<Condition> {
    if selection.selectors.is_empty() {
        return None;
    }
    selection.selectors.iter().try_fold(Condition::any(), |union, selector| {
        selector
            .type_selection
            .as_ref()
            .map(|type_expr| union.add(search_row_type(type_expr, rows, types)))
    })
}

/// `type_expr` tested on the type keys of the search row `rows` names.
fn search_row_type(type_expr: &TypeSelection<Expanded>, rows: &EntityRowRefs, types: &ResolvedNames<EntityTypeName>) -> Condition {
    type_condition(type_expr, &rows.search_column(EntitySearch::EntityTypeNameKeys), types)
}

/// Render one selector's identifier, pattern and type predicates, `ANDed`.
///
/// The three axes of a single [`EntityConstraint<Expanded>`] hold together (clause 5.2.33):
/// `{id:A,type:T}` selects entity `A` *and only if* it is a `T`.
fn selector_condition(rows: &EntityRowRefs, selector: &EntityConstraint<Expanded>, types: &ResolvedNames<EntityTypeName>, test: TypeTest) -> Condition {
    let mut condition = Condition::all();
    match selector.identifier_axis() {
        IdentifierAxis::Ids(ids) => {
            // A warm spatial prefilter can push tens of thousands of candidate
            // ids here, so they bind as one array.
            condition = condition.add(is_any_of(rows.identity_column(Entities::Id), ids.iter().map(Identifier::to_string)));
        }
        IdentifierAxis::Pattern(pattern) => {
            condition = condition.add(pattern_predicate(
                rows.identity_column(Entities::Id),
                pattern,
                PatternIndexes::TrigramsAndByteOrder,
            ));
        }
        IdentifierAxis::Any => {}
    }
    if let Some(type_expr) = &selector.type_selection {
        match test {
            TypeTest::SearchRow => {
                condition = condition.add(search_row_type(type_expr, rows, types));
            }
            TypeTest::MembershipProbe => {
                let memberships = Memberships {
                    side: MembershipSide::Current,
                    schema: rows.schema(),
                };
                condition = condition.add(membership(type_expr, types, &rows.identity_column(Entities::Id), memberships));
            }
            TypeTest::Walked => {}
        }
    }
    condition
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_relations::{Demand, RowSource},
        selector_predicate::condition,
    };
    use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
    use andromeda_ngsi_ld_query::{
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        name_stage::Expanded,
        pattern::Pattern,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_query::entity_row_refs::EntityRowRefs;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use sea_query::{Alias, Condition, Expr, Query, SelectStatement};

    fn ty(name: &str) -> TypeSelection<Expanded> {
        TypeSelection::single(IriBuf::new(format!("https://example.com/{name}")).expect("valid IRI").into())
    }

    fn types() -> ResolvedNames<EntityTypeName> {
        ResolvedNames::from_pairs([("A", 1), ("B", 2)].into_iter().map(|(name, key)| {
            (
                format!("https://example.com/{name}").parse::<EntityTypeName>().expect("valid type name"),
                EntityTypeNameKey::from(key),
            )
        }))
    }

    fn walked() -> RowSource {
        RowSource::TypeMembers {
            first: Box::new(Query::select().take()),
            rest: Vec::new(),
            entities: Demand::NotJoined,
        }
    }

    fn pattern(raw: &str) -> Pattern {
        raw.parse::<Pattern>().expect("valid pattern")
    }

    fn render(selectors: Vec<EntityConstraint<Expanded>>, source: &RowSource) -> Option<SelectStatement> {
        let selection = EntitySelection::builder().selectors(selectors).build();
        let rows = EntityRowRefs::unaliased(None).keyed_by(Alias::new("selected"));
        condition(&selection, &rows, &types(), source).map(|condition: Condition| Query::select().expr(Expr::val(1)).cond_where(condition).take())
    }

    /// Driven by `entities`, a type is a containment test on the search row.
    #[test]
    fn a_type_on_an_entities_driven_statement_tests_the_search_row() {
        let select = render(vec![EntityConstraint::builder().type_selection(Some(ty("A"))).build()], &RowSource::Entities).expect("constrains");
        assert_statement_snapshot!("selector-predicate-a-type-on-an-entities-driven-statement-tests-the-search-row", select);
    }

    /// The walk selected exactly the selectors' types, so type-only selectors
    /// add no filter at all.
    #[test]
    fn type_only_selectors_add_nothing_to_the_walk() {
        let selectors = vec![
            EntityConstraint::builder().type_selection(Some(ty("A"))).build(),
            EntityConstraint::builder().type_selection(Some(ty("B"))).build(),
        ];
        assert!(render(selectors, &walked()).is_none());
    }

    /// A lone selector's pattern filters the walk's identifier; its type is the walk.
    #[test]
    fn a_lone_selector_keeps_only_its_pattern_on_the_walk() {
        let select = render(
            vec![
                EntityConstraint::builder()
                    .type_selection(Some(ty("A")))
                    .id_pattern(Some(pattern("urn:a.*")))
                    .build(),
            ],
            &walked(),
        )
        .expect("constrains");
        assert_statement_snapshot!("selector-predicate-a-lone-selector-keeps-only-its-pattern-on-the-walk", select);
    }

    /// Clause 5.2.33: several selectors pairing a type with a pattern keep each
    /// pairing, the type probed by key for the walk's identifier.
    #[test]
    fn several_selectors_keep_each_type_and_pattern_pairing_as_key_probes() {
        let select = render(
            vec![
                EntityConstraint::builder()
                    .type_selection(Some(ty("A")))
                    .id_pattern(Some(pattern("urn:a.*")))
                    .build(),
                EntityConstraint::builder().type_selection(Some(ty("B"))).build(),
            ],
            &walked(),
        )
        .expect("constrains");
        assert_statement_snapshot!("selector-predicate-several-selectors-keep-each-type-and-pattern-pairing-as-key-probes", select);
    }
}
