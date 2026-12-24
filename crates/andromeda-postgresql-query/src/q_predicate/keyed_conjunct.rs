//! A conjunct of a `q` filter an index answers, and the index paths its
//! candidates are read along.
//!
//! A conjunct is one term with one index path, or a Linked Entity hop beside
//! the entities context sources hold that it reaches (clause 4.5.23.1): the
//! filter states those as an alternative of the hop, and both are read through
//! an index over the Relationship's object. Any other disjunction is left to
//! the walk.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        index_path::{IndexPath, TermRead},
        keyed_branches::union_of,
        keyed_term::{AccessPath, CandidateRead, CensusCount, KeyedCandidates},
        resolved_filter::{ResolvedFilter, ResolvedTerm},
    },
};
use andromeda_ngsi_ld_query::filter::reading::{filter_reading::FilterReading, term_reading::Test};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;

/// One term and the index path its candidates are read along.
#[derive(Debug, Clone, Copy)]
struct KeyedTerm<'r, 'q> {
    /// The term.
    term: &'r ResolvedTerm<'q>,
    /// The path.
    path: IndexPath<'r>,
}

/// One conjunct an index answers.
#[derive(Debug, Clone)]
pub(crate) struct KeyableConjunct<'r, 'q> {
    /// The conjunct.
    conjunct: &'q FilterReading,
    /// One term it holds through.
    leading: KeyedTerm<'r, 'q>,
    /// The other terms it holds through, each read across the Relationship
    /// `leading` is read across.
    alternatives: Vec<KeyedTerm<'r, 'q>>,
}

impl<'r, 'q> KeyableConjunct<'r, 'q> {
    /// Every conjunct of `reading`, resolved as `resolved`, an index answers,
    /// in canonical order.
    pub(crate) fn all_of(reading: &'q FilterReading, resolved: &'r ResolvedFilter<'q>) -> Vec<KeyableConjunct<'r, 'q>> {
        reading
            .conjuncts()
            .iter()
            .zip(resolved.conjuncts())
            .filter_map(|(conjunct, resolved)| KeyableConjunct::of(conjunct, resolved))
            .collect()
    }

    /// `conjunct`, resolved as `resolved`, `None` when no index answers it.
    fn of(conjunct: &'q FilterReading, resolved: &'r ResolvedFilter<'q>) -> Option<KeyableConjunct<'r, 'q>> {
        match resolved {
            ResolvedFilter::Term(term) => Some(KeyableConjunct {
                conjunct,
                leading: KeyedTerm::of(term)?,
                alternatives: Vec::new(),
            }),
            ResolvedFilter::Any(children) => {
                let mut terms = children
                    .iter()
                    .map(|child| match child {
                        ResolvedFilter::Term(term) => KeyedTerm::of(term),
                        ResolvedFilter::All(_) | ResolvedFilter::Any(_) => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                let carrier = terms.first()?.term.carrier();
                let across_one_relationship = terms
                    .iter()
                    .all(|keyed| keyed.path.read() == CandidateRead::Linked && keyed.term.carrier() == carrier);
                let reaches_sources = terms.iter().any(|keyed| matches!(keyed.term.term().test(), Test::Names(_)));
                let leading = terms.pop()?;
                (across_one_relationship && reaches_sources).then_some(KeyableConjunct {
                    conjunct,
                    leading,
                    alternatives: terms,
                })
            }
            ResolvedFilter::All(_) => None,
        }
    }

    /// The attribute its candidates are read through, an instance of which
    /// every Entity it holds for carries.
    pub(crate) fn carrier(&self) -> AttributeNameKey {
        self.leading.term.carrier()
    }

    /// How one candidate is read.
    pub(crate) const fn read(&self) -> CandidateRead {
        self.leading.path.read()
    }

    /// Its candidates read in the branch `rows` names, those of its terms put
    /// together, and what the census says of how many there are.
    pub(crate) fn candidates(&self, rows: &EntityRowRefs, census: CensusCount) -> Option<KeyedCandidates<'q>> {
        let TermRead { select, read, entries } = self.leading.candidates(rows)?;
        let access = self.leading.path.access(self.leading.term);
        if self.alternatives.is_empty() {
            return Some(KeyedCandidates {
                conjunct: self.conjunct,
                select,
                read,
                entries,
                access,
                census,
            });
        }
        let others = self
            .alternatives
            .iter()
            .map(|keyed| keyed.candidates(rows).map(|read| read.select))
            .collect::<Option<Vec<_>>>()?;
        let fixed = access == AccessPath::Fixed && self.alternatives.iter().all(|keyed| keyed.path.access(keyed.term) == AccessPath::Fixed);
        Some(KeyedCandidates {
            conjunct: self.conjunct,
            select: union_of([select].into_iter().chain(others))?,
            read,
            entries: None,
            access: if fixed { AccessPath::Fixed } else { AccessPath::ByValue },
            census,
        })
    }
}

impl<'r, 'q> KeyedTerm<'r, 'q> {
    /// `term` with the index path that answers it, `None` when none does.
    fn of(term: &'r ResolvedTerm<'q>) -> Option<KeyedTerm<'r, 'q>> {
        IndexPath::of(term).map(|path| KeyedTerm { term, path })
    }

    /// The candidates of the term in the branch `rows` names.
    fn candidates(&self, rows: &EntityRowRefs) -> Option<TermRead> {
        self.path.candidates(self.term, rows)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        one_time_gate::CandidateBound,
        q_predicate::{
            keyed_term::{AccessPath, CandidateRead, KeyedCandidates, KeyedConjuncts, keyed_candidates, keyed_conjuncts},
            lowered_filter::reading_of,
        },
        query_names::QueryNames,
    };
    use andromeda_ngsi_ld_query::filter::reading::{
        filter_reading::FilterReading,
        source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("name", 2), ("count", 9), ("hasTrip", 13), ("hasRoute", 14)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    fn trips(numbers: &[u8]) -> Option<SourceHeldTargets> {
        SourceHeldTargets::new(numbers.iter().map(|n| format!("urn:ngsi-ld:Trip:{n}").parse().expect("an identifier")))
    }

    /// `q`, each of its hops also reaching two Trips a context source holds.
    fn reaching(q: &str) -> FilterReading {
        reading_of(q).reaching(&|_, _| JudgedTargets {
            holding: trips(&[1, 2])
                .map(|trips| NamedTargets::new(trips, TargetHolders::Sources))
                .into_iter()
                .collect(),
            ..JudgedTargets::default()
        })
    }

    fn keyed(reading: &FilterReading) -> Vec<KeyedCandidates<'_>> {
        keyed_candidates(reading, &EntityRowRefs::unaliased(None), &names(), |_| CandidateBound::AtMost(1000))
    }

    const NAMED: &str = r#""https://example.com/hasTrip"{"https://example.com/name"}=="x""#;

    /// The Relationship's instances naming an entity a source holds are read
    /// beside those naming one the store holds, each through an index over the
    /// object.
    #[test]
    fn a_hop_that_reaches_context_sources_keeps_its_index_path() {
        let reading = reaching(NAMED);
        let mut keyed = keyed(&reading);
        let read = keyed.pop().expect("the hop is keyed");
        assert!(keyed.is_empty());
        assert_eq!((read.conjunct, read.read, read.access), (&reading, CandidateRead::Linked, AccessPath::ByValue));
        assert!(read.entries.is_none());
        assert_eq!(keyed_conjuncts(&reading, &names()), KeyedConjuncts::Single);
        assert_statement_snapshot!("keyed-conjunct-a-hop-that-reaches-context-sources-keeps-its-index-path", read.select);
    }

    /// A Trip assembled from a stored part is left out of what the store judges,
    /// and the one that holds is named by any instance of the Relationship,
    /// beside the Trip only a source holds, which an annotated one names. The
    /// path stays the one the hop has without them.
    #[test]
    fn a_hop_passing_over_assembled_entities_keeps_its_index_path() {
        let reading = reading_of(NAMED).reaching(&|_, _| JudgedTargets {
            assembled: trips(&[3, 4]),
            holding: [(3, TargetHolders::StoreAndSources), (1, TargetHolders::Sources)]
                .into_iter()
                .filter_map(|(trip, holders)| trips(&[trip]).map(|trips| NamedTargets::new(trips, holders)))
                .collect(),
        });
        let read = keyed(&reading).pop().expect("the hop is keyed");
        assert_eq!((read.conjunct, read.read, read.access), (&reading, CandidateRead::Linked, AccessPath::ByValue));
        assert_statement_snapshot!("keyed-conjunct-a-hop-passing-over-assembled-entities-keeps-its-index-path", read.select);
    }

    /// An entity assembled from a stored part that fails the term is judged by
    /// no part: the hop passes over it and nothing names it. The read is planned
    /// with the identifiers it passes over, of which there may be thousands.
    #[test]
    fn a_hop_passing_over_entities_that_all_fail_it_is_read_by_value() {
        let reading = reading_of(NAMED).reaching(&|_, _| JudgedTargets {
            assembled: trips(&[3]),
            holding: Vec::new(),
        });
        let read = keyed(&reading).pop().expect("the hop is keyed");
        assert_eq!((read.conjunct, read.read, read.access), (&reading, CandidateRead::Linked, AccessPath::ByValue));
        assert_statement_snapshot!("keyed-conjunct-a-hop-passing-over-entities-that-all-fail-it-is-read-by-value", read.select);
    }

    /// Where the tenant never recorded what the hop asks, the store holds no
    /// target of it, and the ones of the sources are read alone.
    #[test]
    fn a_hop_onto_an_attribute_the_store_never_held_reads_the_targets_of_the_sources() {
        let reading = reaching(r#""https://example.com/hasTrip"{"https://example.com/delay"}>3"#);
        let read = keyed(&reading).pop().expect("the named targets are keyed");
        assert_statement_snapshot!(
            "keyed-conjunct-a-hop-onto-an-attribute-the-store-never-held-reads-the-targets-of-the-sources",
            read.select
        );
    }

    /// An index answers a conjunct only when it answers every term it holds
    /// through, and beside a further conjunct both are read.
    #[test]
    fn a_hop_no_index_answers_stays_with_the_walk_where_it_reaches_sources() {
        for q in [
            r#""https://example.com/hasTrip"{"https://example.com/name"}!="x""#,
            r#""https://example.com/hasTrip"{"https://example.com/hasRoute"{"https://example.com/name"}}=="x""#,
            r#""https://example.com/hasTrip"{"https://example.com/name"}=="x"|"https://example.com/count"==1"#,
            r#""https://example.com/hasTrip"{"https://example.com/name"}=="x"|"https://example.com/hasRoute"{"https://example.com/name"}=="x""#,
        ] {
            assert!(keyed(&reaching(q)).is_empty(), "{q}");
            assert_eq!(keyed_conjuncts(&reaching(q), &names()), KeyedConjuncts::Unkeyed, "{q}");
        }
        assert_eq!(keyed(&reaching(&format!("{NAMED};\"https://example.com/count\">1"))).len(), 2);
    }

    /// A disjunction that reaches no source is left to the walk, whatever its
    /// terms are.
    #[test]
    fn two_hops_across_one_relationship_reaching_no_source_are_not_keyed() {
        let reading = reading_of(&format!("{NAMED}|\"https://example.com/hasTrip\"{{\"https://example.com/count\"}}>1"));
        assert!(keyed(&reading).is_empty());
    }
}
