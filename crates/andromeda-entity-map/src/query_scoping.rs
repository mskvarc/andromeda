//! Holding a query's entity selection to the entities a reused Entity Map lists
//! (clause 5.5.14).
//!
//! Clause 5.5.14: "If a subsequent request references an existent `EntityMap`,
//! it shall be used for the purposes of Entity registration matching, and
//! queries shall be filtered to only consider the Entities listed [...] An
//! `EntityMap` fixes the Entities to be considered for subsequent requests
//! based on it."
//!
//! A query names the entities it asks about in two places, and narrowing only
//! one of them narrows nothing: the flat identifier list or pattern a query
//! string carries, and the union of clause 5.2.33 selectors a clause 5.2.23
//! body carries, which is what compilation reads whenever the body carried one.
//! Both the current-state and the temporal bindings scope a follow-up here so
//! the two cannot disagree on what a map fixes.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_map::EntityMap;
use andromeda_ngsi_ld_query::{
    entity_constraint::EntityConstraint,
    entity_selection::ConsideredEntities,
    identifier_axis::IdentifierAxis,
    name_stage::Written,
};
use andromeda_ngsi_ld_request::query::selection_mut::SelectionMut;

/// The entities a live map lists that a selector constraining the identifier by
/// `axis` names: a list's in the order the request wrote it, and otherwise in
/// map order.
///
/// Clause 5.5.14 lets a follow-up specify its own identifiers, by `id` or by
/// `idPattern`, but never widen past what the map fixed, and holds one that
/// specifies none to the whole map.
#[must_use]
pub fn identifiers_named(map: &EntityMap, axis: IdentifierAxis<'_>) -> Vec<Identifier> {
    match axis {
        IdentifierAxis::Ids(ids) => ids.iter().filter(|id| map.contains(id)).cloned().collect(), // clone: the result owns identifiers borrowed from the incoming query
        IdentifierAxis::Pattern(_) | IdentifierAxis::Any => map.entity_ids().filter(|id| axis.admits(id)).cloned().collect(), // clone: the result owns identifiers borrowed from the map
    }
}

/// Hold a query's whole entity selection to the entities a live map lists.
///
/// A query string says what it selects through the flat identifier list and
/// pattern; a clause 5.2.23 body says it through the union of clause 5.2.33
/// selectors, which is what compilation reads whenever the body carried one.
/// Both have to be narrowed, or a POST binding would answer with entities the
/// map does not list. The pattern is spent on the identifiers it matches, which
/// take precedence over it (clause 5.2.8). A selector left with no identifier
/// admits nothing and so contributes nothing to the union; a union emptied that
/// way leaves the request considering no entity at all, which only the flat list
/// can express.
pub fn hold_selection_to_map(map: &EntityMap, selection: SelectionMut<'_>) {
    let SelectionMut {
        id,
        id_pattern,
        entity_selectors: selectors,
    } = selection;
    if selectors.is_empty() {
        match ConsideredEntities::of_request(id.as_deref()) {
            // The list is empty already, where a selector without one names
            // every entity.
            ConsideredEntities::NoEntity => {}
            ConsideredEntities::Selected => {
                let flat = EntityConstraint::<Written>::effective(&[], id.as_deref(), id_pattern, None);
                *id = Some(flat.iter().flat_map(|selector| identifiers_named(map, selector.identifier_axis())).collect());
            }
        }
        return;
    }
    selectors.retain_mut(|selector| {
        let scoped = identifiers_named(map, selector.identifier_axis());
        let admits_an_entity = !scoped.is_empty();
        selector.ids = scoped;
        admits_an_entity
    });
    *id = match selectors.as_slice() {
        // The flat list summarises a single selector, exactly as the clause
        // 5.2.23 body conversion writes it.
        [selector] => selector.named_ids().map(<[Identifier]>::to_vec), // clone: the summary owns its copy of the selector's identifiers
        // Several selectors have no single flat summary, and the union decides.
        [_, _, ..] => None,
        // Every selector was emptied, so the union admits nothing.
        [] => Some(Vec::new()),
    };
}

#[cfg(test)]
mod tests {
    use crate::query_scoping::{hold_selection_to_map, identifiers_named};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::entity_map::EntityMap;
    use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, identifier_axis::IdentifierAxis, name_stage::Written, pattern::Pattern};
    use andromeda_ngsi_ld_request::query::selection_mut::SelectionMut;
    use chrono::{TimeDelta, Utc};

    /// An entity identifier, as the request boundary would have validated it.
    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("a valid NGSI-LD URI")
    }

    /// A live map over the entities this broker holds itself.
    fn map_over(entity_ids: &[&str]) -> EntityMap {
        EntityMap::local(
            identifier("urn:ngsi-ld:EntityMap:scoping"),
            Utc::now() + TimeDelta::hours(1),
            entity_ids.iter().map(|id| identifier(id)),
        )
    }

    /// One clause 5.2.33 selector over the given identifiers.
    fn selector(entity_ids: &[&str]) -> EntityConstraint<Written> {
        EntityConstraint {
            ids: entity_ids.iter().map(|id| identifier(id)).collect(),
            ..EntityConstraint::default()
        }
    }

    /// Hold a selection of these members to `map`.
    fn hold(map: &EntityMap, id: &mut Option<Vec<Identifier>>, id_pattern: Option<&Pattern>, entity_selectors: &mut Vec<EntityConstraint<Written>>) {
        hold_selection_to_map(
            map,
            SelectionMut {
                id,
                id_pattern,
                entity_selectors,
            },
        );
    }

    /// The identifiers a selector was narrowed to, as wire text.
    fn selector_ids(selectors: &[EntityConstraint<Written>]) -> Vec<Vec<&str>> {
        selectors.iter().map(|selector| selector.ids.iter().map(Identifier::as_str).collect()).collect()
    }

    /// The identifiers a flat list was narrowed to, as wire text.
    fn flat_ids(id: Option<&Vec<Identifier>>) -> Vec<&str> {
        id.map_or_default(|ids| ids.iter().map(Identifier::as_str).collect())
    }

    /// The intersection keeps the order the incoming query wrote, because the
    /// clause 4.23 ordering of a follow-up is the request's, not the map's.
    #[test]
    fn the_intersection_preserves_the_incoming_query_order() {
        let map = map_over(&["urn:a", "urn:b"]);
        let incoming = [identifier("urn:b"), identifier("urn:a"), identifier("urn:c")];
        pretty_assertions::assert_eq!(
            identifiers_named(&map, IdentifierAxis::Ids(&incoming)),
            vec![identifier("urn:b"), identifier("urn:a")]
        );
    }

    /// Clause 5.5.14: a request naming no identifier is held to the whole map.
    #[test]
    fn a_request_naming_no_identifier_is_held_to_the_whole_map() {
        let map = map_over(&["urn:a", "urn:b"]);
        pretty_assertions::assert_eq!(identifiers_named(&map, IdentifierAxis::Any), vec![identifier("urn:a"), identifier("urn:b")]);
    }

    /// Clause 5.5.14: a request naming only identifiers the map does not list
    /// is narrowed to an empty set, never widened back to the whole map.
    #[test]
    fn a_request_naming_nothing_the_map_lists_is_narrowed_to_an_empty_set() {
        let map = map_over(&["urn:a"]);
        let incoming = [identifier("urn:outside")];
        pretty_assertions::assert_eq!(identifiers_named(&map, IdentifierAxis::Ids(&incoming)), Vec::<Identifier>::new());
    }

    /// Clause 5.5.14: a query string names its entities in the flat identifier
    /// list, and a follow-up naming none considers everything the map lists.
    #[test]
    fn a_query_string_follow_up_naming_no_identifier_considers_the_whole_map() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
        let mut id = None;
        let mut selectors = Vec::new();

        hold(&map, &mut id, None, &mut selectors);

        pretty_assertions::assert_eq!(flat_ids(id.as_ref()), vec!["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
    }

    /// Clause 5.5.14: "queries shall be filtered to only consider the Entities
    /// listed". A clause 5.2.33 selector is what compilation reads on the POST
    /// binding, so it is narrowed to the intersection with the map.
    #[test]
    fn a_body_selector_is_narrowed_to_the_entities_the_map_lists() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
        let mut id = None;
        let mut selectors = vec![selector(&["urn:ngsi-ld:Vehicle:b", "urn:ngsi-ld:Vehicle:outside"])];

        hold(&map, &mut id, None, &mut selectors);

        pretty_assertions::assert_eq!(selector_ids(&selectors), vec![vec!["urn:ngsi-ld:Vehicle:b"]]);
        pretty_assertions::assert_eq!(flat_ids(id.as_ref()), vec!["urn:ngsi-ld:Vehicle:b"]);
    }

    /// A body selector that named no identifier is held to the whole map, so
    /// the follow-up cannot widen past what the map fixed.
    #[test]
    fn a_body_selector_naming_no_identifier_is_held_to_the_whole_map() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
        let mut id = None;
        let mut selectors = vec![EntityConstraint::default()];

        hold(&map, &mut id, None, &mut selectors);

        pretty_assertions::assert_eq!(selector_ids(&selectors), vec![vec!["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]]);
    }

    /// Clause 5.5.14 excepts "the specification of Entity identifiers" from what
    /// a follow-up repeats, so it may ask for the entities of the map its own
    /// `idPattern` matches, and for none when it matches none.
    #[test]
    fn a_query_string_follow_up_naming_a_pattern_considers_the_entities_of_the_map_it_matches() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a:1", "urn:ngsi-ld:Vehicle:b:1", "urn:ngsi-ld:Vehicle:a:2"]);
        for (pattern, matched) in [
            (":a:", vec!["urn:ngsi-ld:Vehicle:a:1", "urn:ngsi-ld:Vehicle:a:2"]),
            (":b:", vec!["urn:ngsi-ld:Vehicle:b:1"]),
            (":c:", vec![]),
        ] {
            let mut id = None;
            hold(&map, &mut id, Some(&pattern.parse().expect("a valid pattern")), &mut Vec::new());
            assert!(id.is_some(), "a follow-up under a map is held to identifiers");
            pretty_assertions::assert_eq!(flat_ids(id.as_ref()), matched, "{pattern}");
        }
    }

    /// Clause 5.2.8: "`id` takes precedence over `idPattern`". A list the
    /// request left empty still names no entity.
    #[test]
    fn an_identifier_list_is_not_narrowed_or_widened_by_the_pattern_beside_it() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
        let pattern = ":a$".parse().expect("a valid pattern");
        for (named, held) in [(vec!["urn:ngsi-ld:Vehicle:b"], vec!["urn:ngsi-ld:Vehicle:b"]), (vec![], vec![])] {
            let mut id = Some(named.into_iter().map(identifier).collect());
            hold(&map, &mut id, Some(&pattern), &mut Vec::new());
            pretty_assertions::assert_eq!(flat_ids(id.as_ref()), held);
        }
    }

    /// Clause 5.2.33: each selector of a union has a pattern of its own, which
    /// is read over the map alone. One that matches none of it contributes
    /// nothing.
    #[test]
    fn a_body_selector_naming_a_pattern_is_narrowed_to_the_entities_of_the_map_it_matches() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b", "urn:ngsi-ld:Vehicle:c"]);
        let matching = |pattern: &str| EntityConstraint {
            id_pattern: Some(pattern.parse().expect("a valid pattern")),
            ..EntityConstraint::default()
        };
        let mut id = None;
        let mut selectors = vec![matching(":[ab]$"), matching(":outside$"), selector(&["urn:ngsi-ld:Vehicle:c"])];

        hold(&map, &mut id, None, &mut selectors);

        pretty_assertions::assert_eq!(
            selector_ids(&selectors),
            vec![vec!["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"], vec!["urn:ngsi-ld:Vehicle:c"]]
        );
    }

    /// Clause 5.5.14: a follow-up naming only identifiers the map does not list
    /// considers no entity at all, which the emptied flat list carries.
    #[test]
    fn a_body_selector_naming_nothing_the_map_lists_leaves_no_entity_considered() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a"]);
        let mut id = None;
        let mut selectors = vec![selector(&["urn:ngsi-ld:Vehicle:outside"])];

        hold(&map, &mut id, None, &mut selectors);

        assert!(selectors.is_empty(), "a selector admitting nothing contributes nothing to the union");
        pretty_assertions::assert_eq!(id, Some(Vec::new()));
    }

    /// A union keeps only the selectors that still admit an entity, and the
    /// remaining ones decide together.
    #[test]
    fn a_union_keeps_only_the_selectors_the_map_still_admits() {
        let map = map_over(&["urn:ngsi-ld:Vehicle:a", "urn:ngsi-ld:Vehicle:b"]);
        let mut id = None;
        let mut selectors = vec![
            selector(&["urn:ngsi-ld:Vehicle:outside"]),
            selector(&["urn:ngsi-ld:Vehicle:a"]),
            selector(&["urn:ngsi-ld:Vehicle:b"]),
        ];

        hold(&map, &mut id, None, &mut selectors);

        pretty_assertions::assert_eq!(selector_ids(&selectors), vec![vec!["urn:ngsi-ld:Vehicle:a"], vec!["urn:ngsi-ld:Vehicle:b"]]);
        pretty_assertions::assert_eq!(id, None, "several selectors have no single flat summary");
    }

    /// An emptied map admits nothing whatever the follow-up names, on both the
    /// query-string and the body binding: the clause 4.3.6.7 pruning can leave a
    /// map listing no entity at all, and such a map still fixes what a follow-up
    /// considers.
    #[test]
    fn an_emptied_map_leaves_every_binding_considering_no_entity() {
        let map = map_over(&[]);

        let mut string_id = Some(vec![identifier("urn:ngsi-ld:Vehicle:a")]);
        let mut no_selectors = Vec::new();
        hold(&map, &mut string_id, None, &mut no_selectors);
        pretty_assertions::assert_eq!(string_id, Some(Vec::new()));

        let mut body_id = None;
        let mut body_selectors = vec![EntityConstraint::default()];
        hold(&map, &mut body_id, None, &mut body_selectors);
        assert!(body_selectors.is_empty(), "an emptied map admits no selector");
        pretty_assertions::assert_eq!(body_id, Some(Vec::new()));
    }
}
