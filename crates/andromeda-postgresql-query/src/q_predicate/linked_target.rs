//! The entities a chain of Relationships names that context sources may be asked
//! for (clause 4.5.23.1).
//!
//! A `q` hop is compiled to a read of the entities the store holds. A
//! Relationship whose `objectType` declares its objects Internal Linked
//! Entities may name one a context source holds instead, and with split
//! Entities a source may hold a further part of any entity one names (clause
//! 4.3.6.7), so those are listed for the sources to be asked before the query
//! runs. The Relationships are followed from the entities the query selects, a
//! set at each hop: the entities one names are the ones the next is read on.

use crate::{
    entity_row_refs::EntityRowRefs,
    operator::{PatternIndexes, pattern},
    q_predicate::traversal::{LinkedHop, named_objects::NamedObjects},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::filter::{
    listed_holders::{ListedHolders, RegisteredIdentifiers},
    reading::source_held_targets::SourceHeldTargets,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{operator::array_contained_by_keys, pg_array::is_any_of};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Condition, Expr, ExprTrait, Order, Query, SelectStatement, SimpleExpr};

/// The column the identifier of a target is read under.
pub const TARGET_ID_COLUMN: &str = "id";

/// Which rows of the targets a statement lists.
#[derive(Debug, Clone, Copy)]
pub struct TargetPage<'p> {
    /// Which of the entities named are listed, by who holds them.
    pub holders: ListedHolders<'p>,
    /// The keys of the types no context source that holds entities of its own is
    /// registered for, or for some entities alone: a target of these alone that the
    /// store does not hold is left out unless `holders` lists it.
    pub uncovered: &'p [i32],
    /// The keys of those of them no auxiliary source is registered for either, or for
    /// some entities alone: one of these alone that the store holds is left out unless
    /// `holders` lists it.
    pub unsupplemented: &'p [i32],
    /// The object the page starts at, `None` for the first.
    pub from: Option<&'p str>,
    /// The most rows it reads.
    pub at_most: u32,
}

impl TargetPage<'_> {
    /// Whether the statement compares the entities named with identifiers one by one:
    /// with those a Relationship is not read on, or those listed whatever their types.
    #[must_use]
    pub fn names_entities(&self) -> bool {
        match self.holders {
            ListedHolders::SourcesAlone => false,
            ListedHolders::Identified { .. } => true,
            ListedHolders::EveryHolder {
                passed_over,
                registered,
                supplemented,
            } => {
                let by_identifier = || !registered.ids.is_empty() || !supplemented.ids.is_empty();
                passed_over.iter().any(Option::is_some) || !self.uncovered.is_empty() && by_identifier()
            }
        }
    }
}

/// `SELECT DISTINCT "id", "object_type_keys"`: the entities the last
/// Relationship of `chain` names, with the type keys the `objectType` of the
/// instance declares, in the order of their identifiers, as far as `page`
/// reads. The first Relationship is read on the entities whose keys `selected`
/// yields. `None` for an empty chain.
///
/// Listed are the entities that hold no standing current state in the branch
/// `rows` names and that an annotated instance names. Where `page` lists those
/// the store holds too, each comes with the keys of the types it holds of it as
/// `"entity_type_name_keys"`, NULL for one it does not hold, and an instance
/// without an `objectType` lists it with NULL `"object_type_keys"`.
#[must_use]
pub fn linked_targets(selected: SelectStatement, chain: &[AttributeNameKey], rows: &EntityRowRefs, page: TargetPage<'_>) -> Option<SelectStatement> {
    let (last, before) = chain.split_last()?;
    let keys = before.iter().enumerate().fold(selected, |keys, (crossed, relationship)| {
        let hop = LinkedHop::at_depth(crossed + 1);
        hop.entities_named(hop.named_objects(*relationship, rows, keys), rows, passed_over_after(page.holders, crossed))
    });
    let hop = LinkedHop::at_depth(chain.len());
    let NamedObjects { mut select, object } = hop.named_objects(*last, rows, keys);
    let declared = || SimpleExpr::from(Expr::col((hop.instances(), CurrentAttributes::ObjectTypeKeys)));
    select
        .distinct()
        .expr_as(object.clone(), Alias::new(TARGET_ID_COLUMN)) // clone: the object is returned and tested
        .expr_as(declared(), CurrentAttributes::ObjectTypeKeys);
    match page.holders {
        ListedHolders::SourcesAlone => {
            select.and_where(declared().is_not_null());
            if !page.uncovered.is_empty() {
                select.and_where(array_contained_by_keys(declared(), page.uncovered).not());
            }
        }
        ListedHolders::EveryHolder { registered, supplemented, .. } => {
            let stored = select_stored_types(&mut select, &hop, rows);
            if !page.uncovered.is_empty() {
                // A comparison with a NULL array holds for no row, so the types a
                // row lacks list nothing.
                let further = Condition::any()
                    .add(array_contained_by_keys(declared(), page.uncovered).not())
                    .add(array_contained_by_keys(stored.clone(), page.unsupplemented).not()); // clone: the types are tested twice
                let further = registered_among(&object, registered).fold(further, Condition::add);
                let is_supplemented =
                    (page.unsupplemented.len() < page.uncovered.len()).then(|| array_contained_by_keys(declared(), page.unsupplemented).not());
                let supplements: Vec<SimpleExpr> = is_supplemented.into_iter().chain(registered_among(&object, supplemented)).collect();
                select.cond_where(if supplements.is_empty() {
                    further
                } else {
                    let added_to = supplements.into_iter().fold(Condition::any(), Condition::add);
                    further.add(Condition::all().add(stored.is_not_null()).add(added_to))
                });
            }
        }
        ListedHolders::Identified { ids, .. } => {
            select_stored_types(&mut select, &hop, rows);
            select.and_where(named_by(&object, ids));
        }
    }
    if let Some(from) = page.from {
        select.and_where(object.clone().gte(from)); // clone: the object is tested twice
    }
    match page.holders {
        ListedHolders::SourcesAlone => {
            select.and_where(Expr::exists(hop.standing_entity(object, rows)).not());
        }
        ListedHolders::EveryHolder { .. } | ListedHolders::Identified { .. } => {}
    }
    select
        .order_by(Alias::new(TARGET_ID_COLUMN), Order::Asc)
        .order_by(CurrentAttributes::ObjectTypeKeys, Order::Asc)
        .limit(u64::from(page.at_most));
    Some(select)
}

/// Have `select`, the read of what `hop` names, yield the keys of the types the store
/// holds each entity of, and leave out one it holds nothing of that no instance declares
/// a type of. Answers the keys.
fn select_stored_types(select: &mut SelectStatement, hop: &LinkedHop, rows: &EntityRowRefs) -> SimpleExpr {
    let stored = hop.join_standing_types(select, rows);
    let declared = Expr::col((hop.instances(), CurrentAttributes::ObjectTypeKeys));
    select
        .expr_as(stored.clone(), EntitySearch::EntityTypeNameKeys) // clone: the types are returned and tested
        .cond_where(Condition::any().add(declared.is_not_null()).add(stored.clone().is_not_null())); // clone: the types are tested twice
    stored
}

/// Whether `object` names one of `ids`.
fn named_by(object: &SimpleExpr, ids: &[Identifier]) -> SimpleExpr {
    is_any_of(object.clone(), ids.iter().map(Identifier::to_string)) // clone: every test reads the object
}

/// The tests of whether `object` names an entity `registered` identifies, any of
/// which is enough; none where it identifies none.
fn registered_among<'r>(object: &'r SimpleExpr, registered: &'r RegisteredIdentifiers) -> impl Iterator<Item = SimpleExpr> + 'r {
    let named = (!registered.ids.is_empty()).then(|| named_by(object, &registered.ids));
    let matching = registered
        .patterns
        .iter()
        .map(|registered| pattern(object.clone(), registered, PatternIndexes::None)); // clone: every test reads the object
    named.into_iter().chain(matching)
}

/// The entities named by the Relationship crossed after `crossed` others that
/// the next one is not read on, `None` for none.
fn passed_over_after(holders: ListedHolders<'_>, crossed: usize) -> Option<&SourceHeldTargets> {
    match holders {
        ListedHolders::SourcesAlone => None,
        ListedHolders::EveryHolder { passed_over, .. } | ListedHolders::Identified { passed_over, .. } => passed_over.get(crossed).copied().flatten(),
    }
}

/// `SELECT "entity_key"` is what `selected` of [`linked_targets`] yields, under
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
        q_predicate::linked_target::{TargetPage, linked_targets, selected_keys},
    };
    use andromeda_ngsi_ld_query::filter::{
        listed_holders::{ListedHolders, RegisteredIdentifiers},
        reading::source_held_targets::SourceHeldTargets,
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
                holders: ListedHolders::SourcesAlone,
                uncovered: &[],
                unsupplemented: &[],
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
        linked_targets(selected, &chain, &rows, page)
    }

    /// Clause 4.5.23.1: the targets of an annotated instance the store holds no
    /// standing entity for.
    #[test]
    fn one_relationship_lists_its_annotated_targets_the_store_does_not_hold() {
        assert_statement_snapshot!(
            "linked-target-one-relationship-lists-its-annotated-targets-the-store-does-not-hold",
            targets_of(&[34]).expect("a chain of one")
        );
    }

    /// The second Relationship is read on the entities the first names.
    #[test]
    fn a_further_relationship_is_read_on_the_entities_the_one_before_names() {
        assert_statement_snapshot!(
            "linked-target-a-further-relationship-is-read-on-the-entities-the-one-before-names",
            targets_of(&[34, 26]).expect("a chain of two")
        );
    }

    /// A page after the first starts at the object the one before stopped at,
    /// and leaves out what is declared of the uncovered types alone.
    #[test]
    fn a_later_page_starts_at_an_object_and_leaves_out_the_uncovered_types() {
        let page = TargetPage {
            holders: ListedHolders::SourcesAlone,
            uncovered: &[417, 418],
            unsupplemented: &[],
            from: Some("urn:ngsi-ld:Room:7"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-a-later-page-starts-at-an-object-and-leaves-out-the-uncovered-types",
            page_of(&[34], page).expect("a chain of one")
        );
    }

    /// Clause 4.3.6.7: a source may hold a further part of an entity stored here,
    /// so one is listed by the types the store holds of it, annotated or not.
    #[test]
    fn with_split_entities_the_targets_the_store_holds_are_listed_too() {
        let page = TargetPage {
            holders: ListedHolders::EveryHolder {
                passed_over: &[],
                registered: &RegisteredIdentifiers::default(),
                supplemented: &RegisteredIdentifiers::default(),
            },
            uncovered: &[],
            unsupplemented: &[],
            from: None,
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-with-split-entities-the-targets-the-store-holds-are-listed-too",
            page_of(&[34], page).expect("a chain of one")
        );
    }

    /// An entity assembled at the first Relationship is followed from its parts,
    /// so the second is not read on the part stored here.
    #[test]
    fn a_further_relationship_is_not_read_on_the_entities_assembled_before() {
        let assembled = SourceHeldTargets::new(["urn:ngsi-ld:Room:1", "urn:ngsi-ld:Room:2"].map(|id| id.parse().expect("an identifier")));
        let page = TargetPage {
            holders: ListedHolders::EveryHolder {
                passed_over: &[assembled.as_ref()],
                registered: &RegisteredIdentifiers::default(),
                supplemented: &RegisteredIdentifiers::default(),
            },
            uncovered: &[417, 418],
            unsupplemented: &[417, 418],
            from: Some("urn:ngsi-ld:Floor:7"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-a-further-relationship-is-not-read-on-the-entities-assembled-before",
            page_of(&[34, 26], page).expect("a chain of two")
        );
    }

    /// The store may hold any number of entities of a type a source is registered
    /// for some of by their identifiers, so a later page lists only those.
    #[test]
    fn a_later_page_lists_the_registered_entities_of_a_type_left_out() {
        let registered = RegisteredIdentifiers {
            ids: ["urn:ngsi-ld:Room:7", "urn:ngsi-ld:Room:9"]
                .map(|id| id.parse().expect("an identifier"))
                .to_vec(),
            patterns: vec!["^urn:ngsi-ld:Hall:".parse().expect("a pattern")],
        };
        let page = TargetPage {
            holders: ListedHolders::EveryHolder {
                passed_over: &[],
                registered: &registered,
                supplemented: &RegisteredIdentifiers::default(),
            },
            uncovered: &[417],
            unsupplemented: &[417],
            from: Some("urn:ngsi-ld:Room:5"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-a-later-page-lists-the-registered-entities-of-a-type-left-out",
            page_of(&[34], page).expect("a chain of one")
        );
    }

    /// What a chain says of entities known already is read of these alone, by every type,
    /// and through none of those assembled before.
    #[test]
    fn a_listing_of_identified_entities_reads_no_other() {
        let assembled = SourceHeldTargets::new(["urn:ngsi-ld:Room:1"].map(|id| id.parse().expect("an identifier")));
        let page = TargetPage {
            holders: ListedHolders::Identified {
                passed_over: &[assembled.as_ref()],
                ids: &["urn:ngsi-ld:Floor:7", "urn:ngsi-ld:Floor:9"].map(|id| id.parse().expect("an identifier")),
            },
            uncovered: &[],
            unsupplemented: &[],
            from: Some("urn:ngsi-ld:Floor:8"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-a-listing-of-identified-entities-reads-no-other",
            page_of(&[34, 26], page).expect("a chain of two")
        );
    }

    /// Clause 4.3.6.2: an auxiliary source adds to an entity that exists. A type it
    /// alone is registered for, 418 here for every entity and 417 for one of them, is
    /// left out of what the store does not hold, and lists what it does.
    #[test]
    fn a_later_page_lists_what_an_auxiliary_source_adds_to_where_the_store_holds_it() {
        let supplemented = RegisteredIdentifiers {
            ids: vec!["urn:ngsi-ld:Room:7".parse().expect("an identifier")],
            patterns: Vec::new(),
        };
        let page = TargetPage {
            holders: ListedHolders::EveryHolder {
                passed_over: &[],
                registered: &RegisteredIdentifiers::default(),
                supplemented: &supplemented,
            },
            uncovered: &[417, 418],
            unsupplemented: &[417],
            from: Some("urn:ngsi-ld:Room:5"),
            at_most: 11,
        };
        assert_statement_snapshot!(
            "linked-target-a-later-page-lists-what-an-auxiliary-source-adds-to-where-the-store-holds-it",
            page_of(&[34], page).expect("a chain of one")
        );
    }

    #[test]
    fn an_empty_chain_names_no_target() {
        assert!(targets_of(&[]).is_none());
    }
}
