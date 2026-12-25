//! The identifiers one traversal level asks for.

use crate::edge::{LinkedEdge, RemoteEligibility};
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, identifier::Identifier};
use indexmap::{IndexMap, IndexSet};

/// One identifier a level asks for, with whether it may be fetched from
/// outside the local store (clause 4.5.23.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedCandidate {
    /// The Linked Entity's identifier.
    pub id: Identifier,
    /// The types the naming Relationships declare it to be of, each once, as the
    /// representation spells them.
    pub declared: Vec<CoercedTerm>,
    /// Whether any naming Relationship annotated it with an `objectType`.
    pub eligibility: RemoteEligibility,
}

/// Every not yet visited target `edges` name, once each, in first-encounter
/// order, eligible when any naming edge is.
#[must_use]
pub fn candidates_of<'e>(edges: impl IntoIterator<Item = &'e LinkedEdge>, visited: &IndexSet<Identifier>) -> Vec<LinkedCandidate> {
    let mut candidates: IndexMap<&Identifier, (IndexSet<&CoercedTerm>, RemoteEligibility)> = IndexMap::new();
    for edge in edges.into_iter().filter(|edge| !visited.contains(&edge.target)) {
        let (declared, eligibility) = candidates
            .entry(&edge.target)
            .or_insert_with(|| (IndexSet::new(), RemoteEligibility::LocalOnly));
        declared.extend(edge.declared.iter());
        *eligibility = eligibility.either(edge.eligibility());
    }
    // clone: the candidate outlives the edges it was read from
    candidates
        .into_iter()
        .map(|(id, (declared, eligibility))| LinkedCandidate {
            id: id.clone(),
            declared: declared.into_iter().cloned().collect(),
            eligibility,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        candidate::{LinkedCandidate, candidates_of},
        edge::{DeclaredTypes, LinkedEdge, RemoteEligibility},
    };
    use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, identifier::Identifier};
    use andromeda_ngsi_ld_model::attribute::one_or_many::OneOrMany;
    use indexmap::IndexSet;
    use pretty_assertions::assert_eq;

    fn id(raw: &str) -> Identifier {
        format!("urn:ngsi-ld:T:{raw}").parse().expect("valid URI")
    }

    fn edge(target: &str, eligibility: RemoteEligibility) -> LinkedEdge {
        LinkedEdge {
            from: id("A"),
            attribute: "linksTo".parse().expect("valid attribute name"),
            target: id(target),
            declared: match eligibility {
                RemoteEligibility::Eligible => declaring("Thing"),
                RemoteEligibility::LocalOnly => DeclaredTypes::default(),
            },
        }
    }

    fn declaring(raw: &str) -> DeclaredTypes {
        DeclaredTypes::of(Some(&OneOrMany::One(raw.parse().expect("a term"))))
    }

    fn candidate(raw: &str, eligibility: RemoteEligibility) -> LinkedCandidate {
        LinkedCandidate {
            id: id(raw),
            declared: match eligibility {
                RemoteEligibility::Eligible => vec!["Thing".parse().expect("a term")],
                RemoteEligibility::LocalOnly => Vec::new(),
            },
            eligibility,
        }
    }

    #[test]
    fn an_id_named_twice_keeps_its_first_position() {
        let edges = [
            edge("B", RemoteEligibility::LocalOnly),
            edge("C", RemoteEligibility::LocalOnly),
            edge("B", RemoteEligibility::LocalOnly),
        ];
        assert_eq!(
            candidates_of(&edges, &IndexSet::new()),
            vec![candidate("B", RemoteEligibility::LocalOnly), candidate("C", RemoteEligibility::LocalOnly)]
        );
    }

    /// Clause 4.5.23.1: an `objectType` on any naming Relationship declares
    /// the target an Internal Linked Entity.
    #[test]
    fn one_annotated_edge_makes_the_candidate_eligible() {
        let edges = [edge("B", RemoteEligibility::LocalOnly), edge("B", RemoteEligibility::Eligible)];
        assert_eq!(candidates_of(&edges, &IndexSet::new()), vec![candidate("B", RemoteEligibility::Eligible)]);
    }

    /// A source is asked for the target by every type declared of it.
    #[test]
    fn a_candidate_has_every_declared_type_once() {
        let of = |raw| LinkedEdge {
            declared: declaring(raw),
            ..edge("B", RemoteEligibility::Eligible)
        };
        let candidates = candidates_of(&[of("Room"), edge("B", RemoteEligibility::LocalOnly), of("Hall"), of("Room")], &IndexSet::new());
        let declared: Vec<Vec<&str>> = candidates
            .iter()
            .map(|candidate| candidate.declared.iter().map(CoercedTerm::as_str).collect())
            .collect();
        assert_eq!(declared, [["Room", "Hall"]]);
    }

    #[test]
    fn visited_ids_are_never_candidates() {
        let edges = [edge("B", RemoteEligibility::LocalOnly), edge("C", RemoteEligibility::LocalOnly)];
        let visited: IndexSet<Identifier> = [id("B")].into_iter().collect();
        assert_eq!(candidates_of(&edges, &visited), vec![candidate("C", RemoteEligibility::LocalOnly)]);
    }
}
