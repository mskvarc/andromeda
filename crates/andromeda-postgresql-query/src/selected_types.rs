//! The types a query's selection admits, as one test of an Entity's type keys.
//!
//! The selectors of a selection are a union (clause 5.2.33), and each ANDs its
//! type selection (clause 4.17) with its identifiers and pattern, so every
//! Entity the selection selects carries the types one selector's type
//! selection admits. The disjunction of the selectors' type selections holds
//! every such Entity, and a read that tests it drops only Entities the
//! selection drops. A selector with no type selection, or with the wildcard,
//! admits Entities of every type, and the selection then has no such test.
//!
//! Each selector's type selection is rendered as the selection's own type test
//! renders it ([`condition`]), so a union of types, a conjunction, an Entity of
//! several types and a union of selectors read alike.

use crate::type_predicate::condition;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_query::{entity_selection::EntitySelection, name_stage::Expanded, type_selection::TypeSelection};
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use sea_query::{Condition, SimpleExpr};

/// The types the selectors of a selection admit: one alternative per
/// selector, each that selector's type selection.
#[derive(Debug, Clone)]
pub struct SelectedTypes<'s> {
    /// The type selection of every selector, none of them the wildcard.
    selections: Vec<&'s TypeSelection<Expanded>>,
    /// The dictionary keys the selection's types resolved to.
    types: &'s ResolvedNames<EntityTypeName>,
}

impl<'s> SelectedTypes<'s> {
    /// The types `selection` admits, its types resolved by `types`, or `None`
    /// when it admits every type: it has no selector, or one of its selectors
    /// has no type selection or the wildcard.
    #[must_use]
    pub fn of(selection: &'s EntitySelection, types: &'s ResolvedNames<EntityTypeName>) -> Option<SelectedTypes<'s>> {
        let selections = selection
            .selectors
            .iter()
            .map(|selector| match &selector.type_selection {
                Some(alternatives @ TypeSelection::Alternatives(_)) => Some(alternatives),
                Some(TypeSelection::Wildcard) | None => None,
            })
            .collect::<Option<Vec<&TypeSelection<Expanded>>>>()?;
        (!selections.is_empty()).then_some(SelectedTypes { selections, types })
    }

    /// Whether the Entity whose `entity_type_name_keys` column is
    /// `entity_type_name_keys` carries the types one selector admits. A type
    /// the dictionary never recorded is carried by no Entity, so its test is
    /// constant `FALSE`.
    #[must_use]
    pub fn condition(&self, entity_type_name_keys: &SimpleExpr) -> Condition {
        self.selections.iter().fold(Condition::any(), |admitted, selection| {
            admitted.add(condition(selection, entity_type_name_keys, self.types))
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::selected_types::SelectedTypes;
    use andromeda_ngsi_ld_lexicon::{entity_type_iri::EntityTypeIri, entity_type_name::EntityTypeName};
    use andromeda_ngsi_ld_query::{
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        name_stage::Expanded,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_schema::current::EntitySearch;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use sea_query::{Expr, Query, SelectStatement};

    fn iri(name: &str) -> EntityTypeIri {
        format!("https://example.com/{name}").parse().expect("valid IRI")
    }

    /// The type selection of the alternatives `shape`, each a conjunction.
    fn alternatives(shape: &[&[&str]]) -> TypeSelection<Expanded> {
        TypeSelection::of_alternatives(shape.iter().map(|conjunction| conjunction.iter().map(|name| iri(name)).collect()).collect()).expect("a non-empty shape")
    }

    /// The selection of one selector per type selection of `selectors`.
    fn selecting(selectors: Vec<Option<TypeSelection<Expanded>>>) -> EntitySelection {
        EntitySelection::builder()
            .selectors(
                selectors
                    .into_iter()
                    .map(|type_selection| EntityConstraint::builder().type_selection(type_selection).build())
                    .collect(),
            )
            .build()
    }

    /// `A` at key 1, `B` at 2 and `C` at 3.
    fn resolved() -> ResolvedNames<EntityTypeName> {
        ResolvedNames::from_pairs([("A", 1), ("B", 2), ("C", 3)].map(|(name, key)| {
            (
                format!("https://example.com/{name}").parse::<EntityTypeName>().expect("valid type name"),
                EntityTypeNameKey::from(key),
            )
        }))
    }

    fn render(selected: &SelectedTypes<'_>) -> SelectStatement {
        Query::select()
            .expr(Expr::val(1))
            .cond_where(selected.condition(&Expr::col(EntitySearch::EntityTypeNameKeys)))
            .take()
    }

    #[test]
    fn one_type_is_one_containment_test_on_its_key() {
        let selection = selecting(vec![Some(alternatives(&[&["A"]]))]);
        let names = resolved();
        let selected = SelectedTypes::of(&selection, &names).expect("a typed selector admits its type");
        assert_statement_snapshot!("selected-types-one-type-is-one-containment-test-on-its-key", render(&selected));
    }

    /// Clause 5.2.33: an Entity one selector selects is selected, so the test
    /// is the disjunction of the selectors' type selections, a conjunction
    /// within one of them and an alternative of several types within another.
    #[test]
    fn a_union_of_selectors_admits_the_types_of_each_selector() {
        let selection = selecting(vec![Some(alternatives(&[&["A", "B"]])), Some(alternatives(&[&["B"], &["C"]]))]);
        let names = resolved();
        let selected = SelectedTypes::of(&selection, &names).expect("typed selectors admit their types");
        assert_statement_snapshot!("selected-types-a-union-of-selectors-admits-the-types-of-each-selector", render(&selected));
    }

    /// A type the dictionary never recorded is carried by no Entity.
    #[test]
    fn an_unknown_type_admits_no_entity() {
        let selection = selecting(vec![Some(alternatives(&[&["Unrecorded"]]))]);
        let names = resolved();
        let selected = SelectedTypes::of(&selection, &names).expect("a typed selector admits its type");
        assert_statement_snapshot!("selected-types-an-unknown-type-admits-no-entity", render(&selected));
    }

    /// A selector with no type selection or the wildcard admits every type,
    /// and so does a selection of no selector.
    #[test]
    fn a_selector_admitting_every_type_leaves_no_test() {
        let names = resolved();
        for selectors in [
            vec![Some(alternatives(&[&["A"]])), None],
            vec![Some(alternatives(&[&["A"]])), Some(TypeSelection::Wildcard)],
            Vec::new(),
        ] {
            let selection = selecting(selectors);
            assert!(SelectedTypes::of(&selection, &names).is_none(), "{selection:?}");
        }
    }
}
