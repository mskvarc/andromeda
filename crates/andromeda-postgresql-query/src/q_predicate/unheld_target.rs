//! The entities a chain of Relationships names that the store does not hold
//! (clause 4.5.23.1).
//!
//! A `q` hop is compiled to a read of the entities the store holds. A
//! Relationship whose `objectType` declares its objects Internal Linked
//! Entities may name one a context source holds instead, so those are listed
//! for the sources to be asked before the query runs. The Relationships are
//! followed from the entities the query selects, a set at each hop: the
//! entities one names are the ones the next is read on.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::traversal::{LinkedHop, named_objects::NamedObjects},
};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::operator::array_contained_by_keys;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Expr, ExprTrait, Order, Query, SelectStatement};

/// The column the identifier of a target is read under.
pub const TARGET_ID_COLUMN: &str = "id";

/// Which rows of the targets a statement lists.
#[derive(Debug, Clone, Copy)]
pub struct TargetPage<'p> {
    /// The keys of the types no context source is registered for: a target
    /// declared of these alone is left out.
    pub uncovered: &'p [i32],
    /// The object the page starts at, `None` for the first.
    pub from: Option<&'p str>,
    /// The most rows it reads.
    pub at_most: u32,
}

/// `SELECT DISTINCT "id", "object_type_keys"`: the entities the last
/// Relationship of `chain` names through an annotated instance that hold no
/// standing current state in the branch `rows` name, with the type keys the
/// `objectType` declares, in the order of their identifiers, as far as `page`
/// reads. The first Relationship is read on the entities whose keys `selected`
/// yields. `None` for an empty chain.
#[must_use]
pub fn unheld_targets(selected: SelectStatement, chain: &[AttributeNameKey], rows: &EntityRowRefs, page: TargetPage<'_>) -> Option<SelectStatement> {
    let (last, before) = chain.split_last()?;
    let keys = before.iter().enumerate().fold(selected, |keys, (crossed, relationship)| {
        let hop = LinkedHop::at_depth(crossed + 1);
        hop.entities_named(hop.named_objects(*relationship, rows, keys), rows)
    });
    let hop = LinkedHop::at_depth(chain.len());
    let NamedObjects { mut select, object } = hop.named_objects(*last, rows, keys);
    let declared = Expr::col((hop.instances(), CurrentAttributes::ObjectTypeKeys));
    select
        .distinct()
        .expr_as(object.clone(), Alias::new(TARGET_ID_COLUMN)) // clone: the object is returned and tested
        .expr_as(declared.clone(), CurrentAttributes::ObjectTypeKeys) // clone: the types are returned and tested
        .and_where(declared.clone().is_not_null()); // clone: the types are tested twice
    if !page.uncovered.is_empty() {
        select.and_where(array_contained_by_keys(declared, page.uncovered).not());
    }
    if let Some(from) = page.from {
        select.and_where(object.clone().gte(from)); // clone: the object is tested twice
    }
    select
        .and_where(Expr::exists(hop.standing_entity(object, rows)).not())
        .order_by(Alias::new(TARGET_ID_COLUMN), Order::Asc)
        .order_by(CurrentAttributes::ObjectTypeKeys, Order::Asc)
        .limit(u64::from(page.at_most));
    Some(select)
}

/// `SELECT "entity_key"` is what `selected` of [`unheld_targets`] yields, under
/// the column of the entity's own key.
#[must_use]
pub fn selected_keys(rows: &EntityRowRefs) -> SelectStatement {
    let mut select = Query::select();
    select.expr_as(rows.entity_key_column(), Entities::EntityKey);
    select
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        q_predicate::unheld_target::{TargetPage, selected_keys, unheld_targets},
    };
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::SelectStatement;

    /// The statement listing the targets of `chain` from every entity of the
    /// live branch.
    fn targets_of(chain: &[i32]) -> Option<SelectStatement> {
        page_of(
            chain,
            TargetPage {
                uncovered: &[],
                from: None,
                at_most: 11,
            },
        )
    }

    /// The statement listing `page` of the targets of `chain`.
    fn page_of(chain: &[i32], page: TargetPage<'_>) -> Option<SelectStatement> {
        let rows = EntityRowRefs::unaliased(None);
        let mut selected = selected_keys(&rows);
        selected.from(rows.table(Entities::Table));
        let chain: Vec<AttributeNameKey> = chain.iter().copied().map(AttributeNameKey::from).collect();
        unheld_targets(selected, &chain, &rows, page)
    }

    /// Clause 4.5.23.1: the targets of an annotated instance the store holds no
    /// standing entity for.
    #[test]
    fn one_relationship_lists_its_annotated_targets_the_store_does_not_hold() {
        assert_statement_snapshot!(
            "unheld-target-one-relationship-lists-its-annotated-targets-the-store-does-not-hold",
            targets_of(&[34]).expect("a chain of one")
        );
    }

    /// The second Relationship is read on the entities the first names.
    #[test]
    fn a_further_relationship_is_read_on_the_entities_the_one_before_names() {
        assert_statement_snapshot!(
            "unheld-target-a-further-relationship-is-read-on-the-entities-the-one-before-names",
            targets_of(&[34, 26]).expect("a chain of two")
        );
    }

    /// A page after the first starts at the object the one before stopped at,
    /// and leaves out what is declared of the uncovered types alone.
    #[test]
    fn a_later_page_starts_at_an_object_and_leaves_out_the_uncovered_types() {
        let page = TargetPage {
            uncovered: &[417, 418],
            from: Some("urn:ngsi-ld:Room:7"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "unheld-target-a-later-page-starts-at-an-object-and-leaves-out-the-uncovered-types",
            page_of(&[34], page).expect("a chain of one")
        );
    }

    #[test]
    fn an_empty_chain_names_no_target() {
        assert!(targets_of(&[]).is_none());
    }
}
