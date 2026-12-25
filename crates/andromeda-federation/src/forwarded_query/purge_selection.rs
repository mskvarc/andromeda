//! The entities a purge forwarded to one registration names (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_query::{
        ForwardedQuery,
        block_footprint::BlockSelection,
        client_query::ClientQuery,
        id_chunks::{ENCODED_COMMA_LEN, encoded_len},
    },
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, identifier_axis::IdentifierAxis, name_stage::Written, type_selection::TypeSelection};
use std::collections::HashSet;

/// The bytes the identifier `id` takes in a list.
fn listed_len(id: &Identifier) -> usize {
    encoded_len(id.as_str()) + ENCODED_COMMA_LEN
}

/// The bytes `alternative` takes in a type selector.
fn alternative_len(alternative: &[EntityTypeName]) -> usize {
    alternative.iter().map(|name| encoded_len(name.as_str()) + ENCODED_COMMA_LEN).sum()
}

/// The entities one purge names at a source.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PurgeSelection(EntityConstraint<Written>);

impl From<BlockSelection> for PurgeSelection {
    fn from(BlockSelection { ids, id_pattern, entity_type }: BlockSelection) -> PurgeSelection {
        PurgeSelection(EntityConstraint {
            ids,
            id_pattern,
            type_selection: entity_type,
        })
    }
}

impl PurgeSelection {
    /// What every purge `client` sends the source of `registration` names: the
    /// selections a query of the same entities is narrowed to, each once, and none
    /// where no block covers one of them.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`BlockSelection::of`].
    pub(crate) async fn of_registration(
        client: ClientQuery<'_>,
        registration: &ContextSourceRegistration,
        names: &ForwardedNames<'_>,
    ) -> Result<Vec<PurgeSelection>, FederationError> {
        let selectors = client.selectors();
        let mut selections: Vec<PurgeSelection> = Vec::new();
        for block in &registration.coverage.information {
            for selector in selectors.iter() {
                for selection in BlockSelection::of(block, selector, names).await?.into_iter().map(PurgeSelection::from) {
                    if !selections.contains(&selection) {
                        selections.push(selection);
                    }
                }
            }
        }
        Ok(selections)
    }

    /// The `id`, `type` and `idPattern` that name the entities, form-encoded.
    pub(crate) fn to_query_string(&self) -> String {
        let EntityConstraint {
            ids,
            id_pattern,
            type_selection,
        } = self.0.clone(); // clone: the query owns the text it writes
        let mut query = ForwardedQuery::default();
        query.push_selection(BlockSelection {
            ids,
            id_pattern,
            entity_type: type_selection,
        });
        query.to_query_string()
    }

    /// The same entities in as many selections as it takes for each to pass `fits`.
    ///
    /// Where not even one identifier of one type passes, the selection stays whole,
    /// so its source decides whether it takes the request.
    pub(crate) fn spread(self, fits: &impl Fn(&PurgeSelection) -> bool) -> Vec<PurgeSelection> {
        if fits(&self) || !fits(&self.longest_pair()) {
            return vec![self];
        }
        match self.halves() {
            Some(halves) => halves.into_iter().flat_map(|half| half.spread(fits)).collect(),
            None => vec![self],
        }
    }

    /// For each of `purges`, all of those sent to `registration`, the entities its
    /// failure is reported against (Table 5.2.17-1 needs an `entityId` per error).
    ///
    /// They are the identifiers it names, those of them in `covered` alone where one
    /// is, `covered` being the locally selected entities the registration covers. A
    /// purge that names none is reported against the entities of `covered` its pattern
    /// matches, or no other purge asked for by identifier. The registration stands for
    /// a purge that leaves none, and for one only its types tell from another, since
    /// the entities each of the two deleted aren't known here.
    pub(crate) fn reported_ids(purges: &[PurgeSelection], covered: &[Identifier], registration: &Identifier) -> Vec<Vec<Identifier>> {
        let selected: HashSet<&Identifier> = covered.iter().collect();
        let is_asked_for_by_identifier = |id: &Identifier| {
            purges.iter().any(|purge| match purge.0.identifier_axis() {
                IdentifierAxis::Any => false,
                axis @ (IdentifierAxis::Ids(_) | IdentifierAxis::Pattern(_)) => axis.admits(id),
            })
        };
        // clone: a report owns the identifiers it names, and the purges are sent before it is read.
        let asked_for = |purge: &PurgeSelection| -> Vec<Identifier> {
            if purges.iter().filter(|other| other.names_the_identifiers_of(purge)).count() > 1 {
                return Vec::new();
            }
            match purge.0.identifier_axis() {
                IdentifierAxis::Ids(ids) => {
                    let selected: Vec<Identifier> = ids.iter().filter(|id| selected.contains(id)).cloned().collect();
                    if selected.is_empty() { ids.to_vec() } else { selected }
                }
                axis @ IdentifierAxis::Pattern(_) => covered.iter().filter(|id| axis.admits(id)).cloned().collect(),
                IdentifierAxis::Any => covered.iter().filter(|id| !is_asked_for_by_identifier(id)).cloned().collect(),
            }
        };
        let reported = |purge| {
            let asked_for = asked_for(purge);
            if asked_for.is_empty() { vec![registration.clone()] } else { asked_for }
        };
        purges.iter().map(reported).collect()
    }

    /// Whether only the types tell this purge from `other`.
    fn names_the_identifiers_of(&self, other: &PurgeSelection) -> bool {
        let PurgeSelection(EntityConstraint { ids, id_pattern, .. }) = self;
        *ids == other.0.ids && *id_pattern == other.0.id_pattern
    }

    /// The alternatives of the types, none for the wildcard and for no type.
    fn type_alternatives(&self) -> Vec<Vec<EntityTypeName>> {
        match &self.0.type_selection {
            Some(TypeSelection::Alternatives(alternatives)) => alternatives.iter().map(<[EntityTypeName]>::to_vec).collect(),
            Some(TypeSelection::Wildcard) | None => Vec::new(),
        }
    }

    /// These identifiers and `type_selection`, under the same pattern.
    fn with(&self, ids: Vec<Identifier>, type_selection: Option<TypeSelection<Written>>) -> PurgeSelection {
        PurgeSelection(EntityConstraint {
            ids,
            id_pattern: self.0.id_pattern.clone(), // clone: each part of the selection writes the pattern itself
            type_selection,
        })
    }

    /// The longest identifier beside the longest alternative of the types: where the
    /// two fit a URL together, any other two do.
    fn longest_pair(&self) -> PurgeSelection {
        let id = self.0.ids.iter().max_by_key(|id| listed_len(id)).cloned();
        let alternative = self.type_alternatives().into_iter().max_by_key(|alternative| alternative_len(alternative));
        let types = match alternative {
            Some(alternative) => TypeSelection::of_alternatives(vec![alternative]),
            None => self.0.type_selection.clone(), // clone: the pair names the wildcard, or no type, as the selection does
        };
        self.with(id.into_iter().collect(), types)
    }

    /// The selection in two, by whichever of its identifiers and its types take more
    /// of a URL, so the number of parts follows what is written and not one list times
    /// the other. `None` where it has one of each at most.
    fn halves(&self) -> Option<[PurgeSelection; 2]> {
        let ids = self.0.ids.as_slice();
        let alternatives = self.type_alternatives();
        let ids_len: usize = ids.iter().map(listed_len).sum();
        let types_len: usize = alternatives.iter().map(|alternative| alternative_len(alternative)).sum();
        if ids.len() > 1 && (ids_len >= types_len || alternatives.len() < 2) {
            let (first, second) = ids.split_at(ids.len() / 2);
            return Some([first, second].map(|ids| self.with(ids.to_vec(), self.0.type_selection.clone()))); // clone: each half names the types itself
        }
        let (first, second) = alternatives.split_at(alternatives.len() / 2);
        // Half of the types that came out as none would name every entity, so it is no half.
        let of_types = |types: &[Vec<EntityTypeName>]| TypeSelection::of_alternatives(types.to_vec()).map(|types| self.with(ids.to_vec(), Some(types)));
        Some([of_types(first)?, of_types(second)?])
    }
}

#[cfg(test)]
mod tests {
    use crate::forwarded_query::{block_footprint::BlockSelection, purge_selection::PurgeSelection};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;

    fn ids(raw: &[&str]) -> Vec<Identifier> {
        raw.iter().map(|id| id.parse().expect("a valid identifier")).collect()
    }

    fn selection(named: &[&str], pattern: Option<&str>, types: Option<&str>) -> PurgeSelection {
        PurgeSelection::from(BlockSelection {
            ids: ids(named),
            id_pattern: pattern.map(|pattern| pattern.parse().expect("a valid pattern")),
            entity_type: types.map(|types| types.parse().expect("a valid type selection")),
        })
    }

    fn spread(selection: PurgeSelection, budget: usize) -> Vec<String> {
        let fits = |selection: &PurgeSelection| selection.to_query_string().len() <= budget;
        selection.spread(&fits).iter().map(PurgeSelection::to_query_string).collect()
    }

    /// Every type stays named in one of the purges, since one that names none would ask
    /// for every entity.
    #[test]
    fn a_selection_over_the_budget_is_spread_by_its_identifiers_and_its_types() {
        let named = selection(&["urn:v:1", "urn:v:2", "urn:v:3"], None, Some("Bus,Van"));
        pretty_assertions::assert_eq!(spread(named.clone(), 200), ["id=urn%3Av%3A1%2Curn%3Av%3A2%2Curn%3Av%3A3&type=Bus%2CVan"]);
        pretty_assertions::assert_eq!(
            spread(named.clone(), 29),
            [
                "id=urn%3Av%3A1&type=Bus%2CVan",
                "id=urn%3Av%3A2&type=Bus%2CVan",
                "id=urn%3Av%3A3&type=Bus%2CVan"
            ]
        );
        pretty_assertions::assert_eq!(spread(named, 23).len(), 6, "each identifier with each type");
        pretty_assertions::assert_eq!(
            spread(selection(&[], None, Some("(Bus;Tram),Van,Car")), 22),
            ["type=%28Bus%3BTram%29", "type=Van%2CCar"]
        );
    }

    #[test]
    fn a_selection_that_fits_in_no_part_stays_whole() {
        let named = selection(&["urn:v:1", "urn:v:2"], None, Some("Bus,Van"));
        pretty_assertions::assert_eq!(spread(named, 10), ["id=urn%3Av%3A1%2Curn%3Av%3A2&type=Bus%2CVan"]);
        pretty_assertions::assert_eq!(spread(selection(&[], Some("urn:v:.*"), Some("*")), 10), ["type=*&idPattern=urn%3Av%3A.*"]);
    }

    /// Where the types fill the URL, they are what is spread: the identifiers stay
    /// together, and the purges don't grow with them.
    #[test]
    fn the_longer_of_the_two_lists_is_spread() {
        let types: Vec<String> = (10..30).map(|number| format!("{}{number}", "T".repeat(30))).collect();
        let named: Vec<String> = (100..110).map(|number| format!("urn:v:{number}")).collect();
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        let parts = spread(selection(&named, None, Some(&types.join(","))), 400);
        assert!(parts.len() <= 8, "{}", parts.len());
        assert!(parts.iter().all(|part| part.len() <= 400), "{parts:?}");
    }

    /// Table 5.2.17-1: an error names the entity it is about, so a failed purge is
    /// reported against none that another purge of its registration may have deleted.
    #[test]
    fn a_failure_is_reported_against_the_entities_its_purge_asked_for() {
        let covered = ids(&["urn:b:1", "urn:v:1", "urn:v:2"]);
        let registration = ids(&["urn:r:1"]);
        for (purges, expected) in [
            (vec![selection(&["urn:v:2", "urn:v:9"], None, Some("Van"))], vec![ids(&["urn:v:2"])]),
            (vec![selection(&["urn:v:8", "urn:v:9"], None, Some("Van"))], vec![ids(&["urn:v:8", "urn:v:9"])]),
            (vec![selection(&[], None, Some("Bus,Van"))], vec![covered.clone()]),
            (
                vec![selection(&[], Some("urn:v:.*"), Some("Van")), selection(&[], None, Some("Bus"))],
                vec![ids(&["urn:v:1", "urn:v:2"]), ids(&["urn:b:1"])],
            ),
            (
                vec![selection(&["urn:b:1"], None, Some("Bus")), selection(&[], Some("urn:t:.*"), Some("Tram"))],
                vec![ids(&["urn:b:1"]), registration.clone()],
            ),
            (
                vec![selection(&[], None, Some("Bus")), selection(&[], None, Some("Van"))],
                vec![registration.clone(), registration.clone()],
            ),
        ] {
            pretty_assertions::assert_eq!(PurgeSelection::reported_ids(&purges, &covered, &registration[0]), expected, "{purges:?}");
        }
    }
}
