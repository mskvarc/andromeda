//! The entities a purge forwarded to one registration names (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::{
        ForwardedQuery,
        block_footprint::{BlockSelection, Overreach},
        client_purge::{ClientPurge, FilteredBy},
        client_query::ClientQuery,
        covered_types::SelectedTypes,
        id_chunks::{ENCODED_COMMA_LEN, encoded_len},
        purged_members::{BlockPurge, PurgedMembers, PurgedName, add_missing, in_full},
    },
    purge::{report::SelectedEntity, turns::PurgeTurn},
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::{
    entity_constraint::EntityConstraint,
    identifier_axis::IdentifierAxis,
    name_stage::Written,
    pattern::Pattern,
    type_selection::TypeSelection,
};
use std::{
    collections::{HashMap, HashSet},
    mem,
};

pub(crate) mod overlap;

/// The bytes the identifier `id` takes in a list.
fn listed_len(id: &Identifier) -> usize {
    encoded_len(id.as_str()) + ENCODED_COMMA_LEN
}

/// The bytes `alternative` takes in a type selector.
fn alternative_len(alternative: &[EntityTypeName]) -> usize {
    alternative.iter().map(|name| encoded_len(name.as_str()) + ENCODED_COMMA_LEN).sum()
}

/// What one purge names at a source: the entities, and what goes of each.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PurgeSelection {
    /// The entities.
    entities: EntityConstraint<Written>,
    /// The registered pattern their identifiers have to match beside the one the entities
    /// are named by, until they are named by their identifiers.
    within: Option<Pattern>,
    /// The identifiers of those among them that another purge names.
    except: HashSet<Identifier>,
    /// The IRIs of the types they carry.
    types: SelectedTypes,
    /// What goes of each of them.
    members: PurgedMembers,
    /// The attributes among these the client's filters read.
    filtered: Vec<PurgedName>,
    /// What the filters ask of these.
    filtered_by: FilteredBy,
}

impl PurgeSelection {
    /// The entities the selection names, and what `purge` deletes of each.
    fn new(
        BlockSelection {
            ids,
            id_pattern,
            within,
            entity_type,
            types,
        }: BlockSelection,
        purge: &BlockPurge,
    ) -> PurgeSelection {
        PurgeSelection {
            entities: EntityConstraint {
                ids,
                id_pattern,
                type_selection: entity_type,
            },
            within,
            except: HashSet::new(),
            types,
            members: purge.members.clone(), // clone: every selection of a block writes what goes of its entities
            filtered: purge.filtered.clone(),
            filtered_by: purge.filtered_by,
        }
    }

    /// When the purge is sent.
    pub(crate) const fn turn(&self) -> PurgeTurn {
        if self.filtered.is_empty() { PurgeTurn::First } else { PurgeTurn::Last }
    }

    /// Whether a request naming the entities as they are named here reaches no other.
    pub(crate) const fn is_settled(&self) -> bool {
        self.within.is_none()
    }

    /// The query for the entities under `filters`. It finds the ones the registered pattern
    /// leaves out as well.
    pub(crate) fn query(&self, filters: &[(ForwardedParameter, String)]) -> ForwardedQuery {
        let mut query = self.named_entities();
        for (parameter, value) in filters {
            query.push(*parameter, value.clone()); // clone: each query writes the filters itself
        }
        query.push_source_page(None);
        query
    }

    /// The same purge of the entities `ids`, which it [names](PurgeSelection::may_name).
    pub(crate) fn of_entities(&self, ids: Vec<Identifier>) -> PurgeSelection {
        PurgeSelection {
            entities: EntityConstraint {
                ids,
                id_pattern: None,
                type_selection: self.entities.type_selection.clone(), // clone: a purge names the entities of several others
            },
            within: None,
            except: HashSet::new(),
            types: self.types.clone(),
            members: self.members.clone(),
            filtered: self.filtered.clone(),
            filtered_by: self.filtered_by,
        }
    }

    /// The purge of what the filters read alone, after one of whatever else goes. The
    /// purge itself where that is nothing, or the filters read none of it.
    pub(crate) fn apart(self) -> Vec<PurgeSelection> {
        if self.filtered.is_empty() {
            return vec![self];
        }
        let Some(others) = self.members.but(&self.filtered) else {
            return vec![self];
        };
        let first = PurgeSelection {
            entities: self.entities.clone(), // clone: both purges name the entities
            within: self.within.clone(),
            except: self.except.clone(),
            types: self.types.clone(),
            members: others,
            filtered: Vec::new(),
            filtered_by: FilteredBy::Presence,
        };
        let last = PurgeSelection {
            members: PurgedMembers::Listed(self.filtered.clone()), // clone: the purge lists what it is last for
            ..self
        };
        vec![first, last]
    }

    /// What every purge that `client` sends the source of `registration` names: the
    /// selections a query of the same entities is narrowed to, and none where no block
    /// covers one of them or anything `purge` deletes of them.
    ///
    /// Each selection is named once, with what every block that names it gives up: the
    /// first of two purges could delete what the filters read, and the second would then
    /// find nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`BlockSelection::of`] and [`BlockPurge::of`].
    pub(crate) async fn of_registration(
        client: ClientQuery<'_>,
        purge: &ClientPurge<'_>,
        registration: &ContextSourceRegistration,
        names: &ForwardedNames<'_>,
    ) -> Result<Vec<PurgeSelection>, FederationError> {
        let selectors = client.selectors();
        let mut selections: Vec<PurgeSelection> = Vec::new();
        for block in &registration.coverage.information {
            let Some(purge) = BlockPurge::of(purge, block, names).await? else {
                continue;
            };
            for selector in selectors.iter() {
                let covered = BlockSelection::of(block, selector, Overreach::Forbidden, names).await?;
                for selection in covered.into_iter().map(|entities| PurgeSelection::new(entities, &purge)) {
                    selection.join_into(&mut selections);
                }
            }
        }
        Ok(selections)
    }

    /// Add the selection to `selections`, to the one of them that names the same entities
    /// where there is one.
    pub(super) fn join_into(self, selections: &mut Vec<PurgeSelection>) {
        match selections
            .iter_mut()
            .find(|known| known.entities == self.entities && known.within == self.within)
        {
            Some(known) => known.join(self),
            None => selections.push(self),
        }
    }

    /// Take in what goes of the same entities by `other`.
    pub(crate) fn join(&mut self, other: PurgeSelection) {
        let members = mem::replace(&mut self.members, PurgedMembers::Entity);
        self.members = members.joined(other.members);
        add_missing(&mut self.filtered, other.filtered);
        self.filtered_by = self.filtered_by.max(other.filtered_by);
    }

    /// The same purge, each attribute named by its IRI.
    pub(crate) fn in_full(self) -> PurgeSelection {
        PurgeSelection {
            members: self.members.in_full(),
            filtered: in_full(self.filtered),
            ..self
        }
    }

    /// The `id`, `type` and `idPattern` that name the entities and the `drop` or `keep`
    /// that says what goes of them, form-encoded.
    pub(crate) fn to_query_string(&self) -> String {
        let mut query = self.named_entities();
        if let Some((parameter, names)) = self.members.parameter() {
            query.push(parameter, names);
        }
        query.to_query_string()
    }

    /// A query with the `id`, `type` and `idPattern` that name the entities, and nothing
    /// else.
    fn named_entities(&self) -> ForwardedQuery {
        let EntityConstraint {
            ids,
            id_pattern,
            type_selection,
        } = self.entities.clone(); // clone: the query owns the text it writes
        let mut query = ForwardedQuery::default();
        query.push_selection(BlockSelection {
            ids,
            id_pattern,
            entity_type: type_selection,
            ..BlockSelection::default()
        });
        query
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
    /// They are the identifiers it names, but for those of an entity in `selected`, the
    /// locally selected ones, that is of none of its types. A purge that names none is
    /// reported against those of `covered`, the locally selected entities the registration
    /// covers, that are of its types and that its pattern matches, or that no other purge
    /// asked for the same members of by identifier. The registration stands for a purge
    /// that leaves none, and for one only its types tell from another, since the entities
    /// each of the two deleted aren't known here.
    pub(crate) fn reported_ids(
        purges: &[&PurgeSelection],
        covered: &[&SelectedEntity],
        selected: &[SelectedEntity],
        registration: &Identifier,
    ) -> Vec<Vec<Identifier>> {
        let known: HashMap<&Identifier, &[EntityTypeName]> = selected.iter().map(|entity| (&entity.id, entity.types.as_slice())).collect();
        let is_asked_for_by_identifier = |entity: &SelectedEntity, members: &PurgedMembers| {
            let mut alike = purges
                .iter()
                .filter(|purge| purge.members == *members && purge.types.are_carried_by(&entity.types));
            alike.any(|purge| match purge.entities.identifier_axis() {
                IdentifierAxis::Any => false,
                axis @ (IdentifierAxis::Ids(_) | IdentifierAxis::Pattern(_)) => axis.admits(&entity.id),
            })
        };
        // clone: a report owns the identifiers it names, and the purges are sent before it is read.
        let asked_for = |purge: &PurgeSelection| -> Vec<Identifier> {
            if purges.iter().filter(|other| other.differs_by_types_from(purge)).count() > 1 {
                return Vec::new();
            }
            let of_its_types = covered.iter().filter(|entity| purge.types.are_carried_by(&entity.types));
            match purge.entities.identifier_axis() {
                IdentifierAxis::Ids(ids) => {
                    let may_be_asked_for = |id: &&Identifier| known.get(id).is_none_or(|types| purge.types.are_carried_by(types));
                    ids.iter().filter(may_be_asked_for).cloned().collect()
                }
                axis @ IdentifierAxis::Pattern(_) => of_its_types.map(|entity| &entity.id).filter(|id| axis.admits(id)).cloned().collect(),
                IdentifierAxis::Any => {
                    let asked_for = of_its_types.filter(|entity| !is_asked_for_by_identifier(entity, &purge.members));
                    asked_for.map(|entity| entity.id.clone()).collect()
                }
            }
        };
        let reported = |purge| {
            let asked_for = asked_for(purge);
            if asked_for.is_empty() { vec![registration.clone()] } else { asked_for }
        };
        purges.iter().copied().map(reported).collect()
    }

    /// Whether nothing but the types tells this purge from `other`.
    fn differs_by_types_from(&self, other: &PurgeSelection) -> bool {
        let EntityConstraint { ids, id_pattern, .. } = &self.entities;
        *ids == other.entities.ids && *id_pattern == other.entities.id_pattern && self.members == other.members
    }

    /// The alternatives of the types, none for the wildcard and for no type.
    fn type_alternatives(&self) -> Vec<Vec<EntityTypeName>> {
        match &self.entities.type_selection {
            Some(TypeSelection::Alternatives(alternatives)) => alternatives.iter().map(<[EntityTypeName]>::to_vec).collect(),
            Some(TypeSelection::Wildcard) | None => Vec::new(),
        }
    }

    /// These identifiers and `type_selection`, under the same pattern and with the same
    /// members to go.
    fn with(&self, ids: Vec<Identifier>, type_selection: Option<TypeSelection<Written>>) -> PurgeSelection {
        PurgeSelection {
            entities: EntityConstraint {
                ids,
                id_pattern: self.entities.id_pattern.clone(), // clone: each part of the selection writes the pattern itself
                type_selection,
            },
            within: self.within.clone(),
            except: self.except.clone(),
            types: self.types.clone(),     // clone: a part names some of the types at most
            members: self.members.clone(), // clone: each part of the selection writes the members itself
            filtered: self.filtered.clone(),
            filtered_by: self.filtered_by,
        }
    }

    /// The longest identifier beside the longest alternative of the types: where the
    /// two fit a URL together, any other two do.
    fn longest_pair(&self) -> PurgeSelection {
        let id = self.entities.ids.iter().max_by_key(|id| listed_len(id)).cloned();
        let alternative = self.type_alternatives().into_iter().max_by_key(|alternative| alternative_len(alternative));
        let types = match alternative {
            Some(alternative) => TypeSelection::of_alternatives(vec![alternative]),
            None => self.entities.type_selection.clone(), // clone: the pair names the wildcard, or no type, as the selection does
        };
        self.with(id.into_iter().collect(), types)
    }

    /// The selection in two, by whichever of its identifiers and its types take more
    /// of a URL, so the number of parts follows what is written and not one list times
    /// the other. `None` where it has one of each at most.
    fn halves(&self) -> Option<[PurgeSelection; 2]> {
        let ids = self.entities.ids.as_slice();
        let alternatives = self.type_alternatives();
        let ids_len: usize = ids.iter().map(listed_len).sum();
        let types_len: usize = alternatives.iter().map(|alternative| alternative_len(alternative)).sum();
        if ids.len() > 1 && (ids_len >= types_len || alternatives.len() < 2) {
            let (first, second) = ids.split_at(ids.len() / 2);
            return Some([first, second].map(|ids| self.with(ids.to_vec(), self.entities.type_selection.clone()))); // clone: each half names the types itself
        }
        let (first, second) = alternatives.split_at(alternatives.len() / 2);
        // Half of the types that came out as none would name every entity, so it is no half.
        let of_types = |types: &[Vec<EntityTypeName>]| TypeSelection::of_alternatives(types.to_vec()).map(|types| self.with(ids.to_vec(), Some(types)));
        Some([of_types(first)?, of_types(second)?])
    }
}

#[cfg(test)]
impl PurgeSelection {
    /// The purge of the attributes `names` of every entity.
    pub(crate) fn dropping(names: &[&str]) -> PurgeSelection {
        let members = PurgedMembers::Listed(names.iter().map(|name| PurgedName::of(name)).collect());
        PurgeSelection::new(
            BlockSelection::default(),
            &BlockPurge {
                members,
                filtered: Vec::new(),
                filtered_by: FilteredBy::Presence,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        forwarded_query::{
            block_footprint::BlockSelection,
            client_purge::FilteredBy,
            covered_types::SelectedTypes,
            purge_selection::PurgeSelection,
            purged_members::{BlockPurge, PurgedMembers, PurgedName},
        },
        purge::report::SelectedEntity,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{name_stage::Written, type_selection::TypeSelection};

    fn ids(raw: &[&str]) -> Vec<Identifier> {
        raw.iter().map(|id| id.parse().expect("a valid identifier")).collect()
    }

    fn selection(named: &[&str], pattern: Option<&str>, types: Option<&str>) -> PurgeSelection {
        let entity_type: Option<TypeSelection<Written>> = types.map(|types| types.parse().expect("a valid type selection"));
        let alternatives = match &entity_type {
            Some(TypeSelection::Alternatives(alternatives)) => alternatives.iter().map(<[_]>::to_vec).collect(),
            Some(TypeSelection::Wildcard) | None => Vec::new(),
        };
        let entities = BlockSelection {
            ids: ids(named),
            id_pattern: pattern.map(|pattern| pattern.parse().expect("a valid pattern")),
            within: None,
            entity_type,
            types: SelectedTypes(alternatives),
        };
        PurgeSelection::new(
            entities,
            &BlockPurge {
                members: PurgedMembers::Entity,
                filtered: Vec::new(),
                filtered_by: FilteredBy::Presence,
            },
        )
    }

    /// `selection`, with `attribute` alone to go.
    fn dropping(selection: PurgeSelection, attribute: &str) -> PurgeSelection {
        PurgeSelection {
            members: PurgedMembers::Listed(vec![PurgedName::of(attribute)]),
            ..selection
        }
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
    /// reported against none that another purge of its registration may have deleted, and
    /// none of a type it didn't ask for.
    #[test]
    fn a_failure_is_reported_against_the_entities_its_purge_asked_for() {
        let selected = [("urn:b:1", &["Bus"][..]), ("urn:v:1", &["Van"]), ("urn:v:2", &["Van", "Camper"])].map(|(id, types)| SelectedEntity {
            id: id.parse().expect("a valid identifier"),
            types: types.iter().map(|name| name.parse().expect("a valid type name")).collect(),
        });
        let covered: Vec<&SelectedEntity> = selected.iter().collect();
        let registration = ids(&["urn:r:1"]);
        for (purges, expected) in [
            (vec![selection(&["urn:v:2", "urn:v:9"], None, Some("Van"))], vec![ids(&["urn:v:2", "urn:v:9"])]),
            (vec![selection(&["urn:v:8", "urn:v:9"], None, Some("Van"))], vec![ids(&["urn:v:8", "urn:v:9"])]),
            (vec![selection(&["urn:t:1", "urn:v:1"], None, Some("Tram"))], vec![ids(&["urn:t:1"])]),
            (vec![selection(&["urn:v:1"], None, Some("Tram"))], vec![registration.clone()]),
            (vec![selection(&[], None, Some("Bus,Van"))], vec![ids(&["urn:b:1", "urn:v:1", "urn:v:2"])]),
            (vec![selection(&[], None, Some("(Van;Camper)"))], vec![ids(&["urn:v:2"])]),
            (vec![selection(&[], None, None)], vec![ids(&["urn:b:1", "urn:v:1", "urn:v:2"])]),
            (vec![selection(&[], Some("urn:.*"), Some("Tram"))], vec![registration.clone()]),
            (
                vec![selection(&[], None, Some("Bus")), selection(&[], Some("urn:b:.*"), Some("Van"))],
                vec![ids(&["urn:b:1"]), registration.clone()],
            ),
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
            (
                vec![
                    dropping(selection(&["urn:v:1"], None, Some("Van")), "speed"),
                    dropping(selection(&[], None, Some("Van")), "brand"),
                ],
                vec![ids(&["urn:v:1"]), ids(&["urn:v:1", "urn:v:2"])],
            ),
        ] {
            let asked: Vec<&PurgeSelection> = purges.iter().collect();
            let reported = PurgeSelection::reported_ids(&asked, &covered, &selected, &registration[0]);
            pretty_assertions::assert_eq!(reported, expected, "{purges:?}");
        }
    }
}
