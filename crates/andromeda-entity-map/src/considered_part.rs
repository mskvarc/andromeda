//! Which entities of a reused Entity Map one request considers (clause
//! 5.5.14).

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_map::EntityMap;
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, identifier_axis::IdentifierAxis, name_stage::NameStage};
use std::collections::HashSet;

/// The entities of a reused map one request considers.
///
/// Clause 5.5.14 holds a follow-up to the parameters of the request that
/// created the map "except for the specification of Entity identifiers", so a
/// request may ask about some of the map's entities alone. Preparing its page
/// establishes nothing about the others.
#[derive(Debug, PartialEq, Eq)]
pub enum ConsideredPart {
    /// The request specifies no identifier and considers every entity the map
    /// lists.
    Whole,
    /// The request specifies identifiers and considers these alone.
    Named(HashSet<Identifier>),
}

impl ConsideredPart {
    /// The entities of `map` a request with the entity selectors `written`
    /// considers, the selectors as the request wrote them, before the map
    /// narrows them.
    ///
    /// Once one selector of a union specifies identifiers, by `id` or by
    /// `idPattern`, an entity none of them names counts as not considered, even
    /// when a selector naming no identifier selects it: the map records no
    /// types, so nothing says which selector the entity belongs to.
    #[must_use]
    pub fn of<S: NameStage>(map: &EntityMap, written: &[EntityConstraint<S>]) -> ConsideredPart {
        let mut ids: HashSet<&Identifier> = HashSet::new();
        let mut patterns = Vec::new();
        for selector in written {
            match selector.identifier_axis() {
                IdentifierAxis::Ids(named) => ids.extend(named),
                IdentifierAxis::Pattern(pattern) => patterns.push(pattern),
                IdentifierAxis::Any => {}
            }
        }
        if ids.is_empty() && patterns.is_empty() {
            return ConsideredPart::Whole;
        }
        let named = |id: &&Identifier| ids.contains(id) || patterns.iter().any(|pattern| pattern.is_match(id.as_str()));
        ConsideredPart::Named(map.entity_ids().filter(named).cloned().collect()) // clone: the part outlives the borrow of the map
    }

    /// Whether the request considers the entity `id`.
    #[must_use]
    pub fn holds(&self, id: &Identifier) -> bool {
        match self {
            ConsideredPart::Whole => true,
            ConsideredPart::Named(named) => named.contains(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::considered_part::ConsideredPart;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::entity_map::EntityMap;
    use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::Written};
    use chrono::{TimeZone, Utc};

    fn identifier(value: &str) -> Identifier {
        value.parse().expect("a valid test identifier")
    }

    /// A map listing two cars and a bus.
    fn map() -> EntityMap {
        let expires_at = Utc.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).single().expect("a valid instant");
        let listed = ["urn:car:1", "urn:car:2", "urn:bus:1"].map(identifier);
        EntityMap::local(identifier("urn:ngsi-ld:EntityMap:1"), expires_at, listed)
    }

    /// A selector of `entity_type` naming `ids` and `id_pattern`.
    fn selector(entity_type: &str, ids: &[&str], id_pattern: Option<&str>) -> EntityConstraint<Written> {
        EntityConstraint {
            ids: ids.iter().copied().map(identifier).collect(),
            id_pattern: id_pattern.map(|text| text.parse().expect("a valid pattern")),
            type_selection: Some(entity_type.parse().expect("a valid type")),
        }
    }

    /// The entities of [`map`] a request of these selectors considers.
    fn considered(written: &[EntityConstraint<Written>]) -> Vec<String> {
        let map = map();
        let part = ConsideredPart::of(&map, written);
        map.entity_ids().filter(|id| part.holds(id)).map(ToString::to_string).collect()
    }

    #[test]
    fn a_request_specifying_no_identifier_considers_the_whole_map() {
        let written = [selector("Car", &[], None), selector("Bus", &[], None)];
        pretty_assertions::assert_eq!(ConsideredPart::of(&map(), &written), ConsideredPart::Whole);
        pretty_assertions::assert_eq!(considered(&written), ["urn:car:1", "urn:car:2", "urn:bus:1"]);
    }

    /// Clause 5.5.14: an identifier the map does not list widens nothing.
    #[test]
    fn a_request_naming_identifiers_considers_those_the_map_lists() {
        pretty_assertions::assert_eq!(considered(&[selector("Car", &["urn:car:2", "urn:car:9"], None)]), ["urn:car:2"]);
        pretty_assertions::assert_eq!(considered(&[selector("Car", &["urn:car:9"], None)]), Vec::<String>::new());
    }

    /// Clause 5.2.8: "`id` takes precedence over `idPattern`".
    #[test]
    fn a_pattern_names_the_entities_it_matches_unless_an_id_is_given() {
        pretty_assertions::assert_eq!(considered(&[selector("Car", &[], Some("^urn:car:"))]), ["urn:car:1", "urn:car:2"]);
        pretty_assertions::assert_eq!(considered(&[selector("Car", &["urn:car:1"], Some("^urn:car:"))]), ["urn:car:1"]);
    }

    /// The bus belongs to the selector that names no identifier, which the map
    /// cannot tell from a car the other selector leaves out.
    #[test]
    fn an_entity_only_a_selector_without_identifiers_can_select_is_not_considered_beside_one_that_names_some() {
        pretty_assertions::assert_eq!(considered(&[selector("Car", &["urn:car:1"], None), selector("Bus", &[], None)]), ["urn:car:1"]);
        pretty_assertions::assert_eq!(
            considered(&[selector("Car", &["urn:car:1"], None), selector("Bus", &[], Some("^urn:bus:"))]),
            ["urn:car:1", "urn:bus:1"]
        );
    }
}
