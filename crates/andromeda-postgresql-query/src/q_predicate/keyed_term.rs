//! The Query Terms of a `q` expression an index answers on the page's
//! behalf, and the candidates the index reads for each.
//!
//! Six terms qualify: an equality with one operand on an attribute's own
//! value, read through the typed value indexes and the containment keys of the
//! structured value ([`keyed_value_equality`](crate::q_predicate::keyed_value_equality)),
//! an equality on a sub-attribute's own value, read through
//! `idx_ca_sub_eq_keys`
//! ([`keyed_equality`](crate::q_predicate::sub_attribute::keyed_equality)),
//! a `~=` on an attribute's own value, read through the trigram indexes
//! ([`keyed_pattern`](crate::q_predicate::keyed_pattern)), an ordering or
//! a range on an attribute's own value with number, `DateTime`, `Date` or
//! `Time` operands, read through the typed value indexes
//! ([`keyed_ordering`](crate::q_predicate::keyed_ordering)), and the bare
//! existence of an attribute, read through the GIN over the search row's
//! attribute names ([`keyed_existence`](crate::q_predicate::keyed_existence)),
//! and a Linked Entity hop whose inner term is one of the others or an
//! equality with several operands on an own value, read inward from the
//! linked entities its inner term keeps
//! ([`keyed_hop`](crate::q_predicate::keyed_hop)). Each candidate
//! is rechecked by the condition the term compiles to, or is a match as it is
//! read, so the candidates are exactly the Entities the term keeps.
//!
//! The candidate statement is unbounded. The planner cannot price any of the
//! terms (it underestimates a broad one by orders of magnitude), and a
//! statement whose matches are many is answered sooner by walking the
//! selection than by fetching every match through the index, so each
//! statement that reads the candidates bounds them by the most it can use and
//! walks past that bound, which it sets by how one candidate is read
//! ([`CandidateRead`]). Of a conjunction, the statement reads each
//! conjunct an index answers in turn and is cut from the first whose
//! candidates stay within their bound, so a common conjunct read first costs
//! only its bounded read before a rare one answers.

use crate::{
    entity_row_refs::EntityRowRefs,
    one_time_gate::CandidateBound,
    q_predicate::{
        keyed_branches::BoundedCandidates,
        keyed_existence::existence_candidates,
        keyed_hop::{hop_candidates, inward_hop},
        keyed_ordering::{OperandOrder, index_order, ordering_candidates},
        keyed_pattern::pattern_candidates,
        keyed_value_equality::value_equality_candidates,
        resolved_filter::{ResolvedFilter, ResolvedHop, ResolvedTerm},
        sub_attribute::keyed_equality::equality_candidates,
    },
    query_names::QueryNames,
};
use andromeda_ngsi_ld_query::{
    filter::reading::{
        filter_reading::FilterReading,
        operand::Operand,
        scalar_test::ScalarTest,
        term_reading::{TermReading, Test},
        terminal::Terminal,
        value_test::Polarity,
    },
    pattern::Pattern,
};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;
use std::slice::from_ref;

/// How the index path reads one candidate, by which a statement sets how many
/// it reads before it walks the selection instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateRead {
    /// The index offers rows that may match and the term's condition rechecks
    /// each against its value: a trigram, a sub-attribute key or an
    /// equality's containment key match.
    Rechecked,
    /// The candidates are a range of a B-tree over the compared value, each
    /// a match as the index yields it.
    Ranged,
    /// The index offers the Entities whose search row names the attribute,
    /// and one probe of the grain constraint's leading columns confirms each.
    Probed,
    /// The inner term's index offers the linked entities it keeps, and an
    /// index over the object reaches each instance naming one, a match as it
    /// is read.
    Linked,
}

/// One term of a `q` filter's top-level conjunction and the candidates the
/// index path reads for it.
#[derive(Debug, Clone)]
pub struct KeyedCandidates<'q> {
    /// The term the candidates answer, which the page leaves out of the
    /// filter it applies to them.
    pub term: &'q TermReading,
    /// `SELECT "entity_key" …`, every candidate.
    pub select: SelectStatement,
    /// How one candidate is read.
    pub read: CandidateRead,
    /// `SELECT * …` over the index entries that bound the candidates from
    /// above, each counted by an index-only scan. They are the rows an
    /// equality on an own value or an ordering keeps, read through each typed
    /// field's B-tree on its columns alone, and an equality's structured
    /// values that contain the operand, their members unread. A count of them
    /// only bounds the candidates, so one above them sends the page on to its
    /// walk and never cuts it from a set missing a match. `None` for a read a
    /// GIN gathers or a hop joins, which no bound stops early.
    pub entries: Option<SelectStatement>,
    /// What the census says of how many candidates the read finds.
    pub census: CensusCount,
}

/// What the census says of how many candidates a keyed read finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CensusCount {
    /// The census counts the attribute the term is read through within the
    /// read's bound, so the read holds every candidate and answers.
    WithinBound,
    /// The census counted nothing of the attribute, or more instances than
    /// the bound.
    Unbounded,
}

/// The conjuncts of a filter an index answers, as the census is read for
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyedConjuncts {
    /// No conjunct is keyed.
    Unkeyed,
    /// One conjunct is keyed, taken without a count.
    Single,
    /// Two or more contend, each read through one of these attributes, which
    /// the census is read for: sorted, each once.
    Contended(Vec<AttributeNameKey>),
}

/// The terms of the top-level conjunction of `reading` the index path answers
/// for the page, in the order it reads them, each with its candidates read in
/// the branch `rows` names, read as far as `bound` admits for how they are
/// read. None when no term is keyed.
///
/// Only a conjunct can narrow the page to its candidates: an entity a
/// disjunction keeps for another arm need not be one of them. A filter no
/// Entity can match, its names resolved through `names`, offers none.
///
/// A conjunct whose census count (`names.carriers`) fits its bound is read
/// alone, the smallest such count first: its candidates are Entities holding
/// an instance of the attribute it is read through, so the index answers it
/// whole and the page never reads another. Otherwise every conjunct is read in
/// canonical order, since the census bounds a value test's candidates and says
/// nothing of how few it keeps. A conjunct whose candidates are read whole
/// always answers, so none is read after it. Only the conjuncts read have
/// their statements built.
#[must_use]
pub fn keyed_candidates<'q>(
    reading: &'q FilterReading,
    rows: &EntityRowRefs,
    names: &QueryNames,
    bound: impl Fn(CandidateRead) -> CandidateBound,
) -> Vec<KeyedCandidates<'q>> {
    let Some(resolved) = ResolvedFilter::of(reading, names) else {
        return Vec::new();
    };
    let keyable = keyable_conjuncts(&resolved);
    let fitting = keyable
        .iter()
        .enumerate()
        .filter_map(|(position, (term, path))| {
            let instances = names.carriers.instances(term.carrier())?;
            bound(path.read()).admits(instances).then_some((instances, position))
        })
        .min();
    if let Some((_, position)) = fitting {
        return keyable
            .get(position)
            .and_then(|&(term, path)| keyed(term, path, rows, CensusCount::WithinBound))
            .into_iter()
            .collect();
    }
    let whole = keyable.iter().position(|(_, path)| bound(path.read()) == CandidateBound::Whole);
    let read = whole.map_or(keyable.len(), |position| position + 1);
    keyable
        .into_iter()
        .take(read)
        .filter_map(|(term, path)| keyed(term, path, rows, CensusCount::Unbounded))
        .collect()
}

/// The conjuncts of `reading` an index answers, as the census is read for
/// them before `reading` is rendered: the attribute each is read through when
/// two or more contend, and none otherwise, since one conjunct is taken
/// without a count. Each conjunct is told apart by the index path it would be
/// read along, and no statement is built.
#[must_use]
pub fn keyed_conjuncts(reading: &FilterReading, names: &QueryNames) -> KeyedConjuncts {
    let Some(resolved) = ResolvedFilter::of(reading, names) else {
        return KeyedConjuncts::Unkeyed;
    };
    let keyable = keyable_conjuncts(&resolved);
    match keyable.len() {
        0 => KeyedConjuncts::Unkeyed,
        1 => KeyedConjuncts::Single,
        _ => {
            let mut carriers: Vec<AttributeNameKey> = keyable.into_iter().map(|(term, _)| term.carrier()).collect();
            carriers.sort_unstable_by_key(|carrier| carrier.get());
            carriers.dedup();
            KeyedConjuncts::Contended(carriers)
        }
    }
}

/// Every term of the top-level conjunction of `resolved` an index answers, in
/// canonical order, each with the index path its candidates are read along.
fn keyable_conjuncts<'r, 'q>(resolved: &'r ResolvedFilter<'q>) -> Vec<(&'r ResolvedTerm<'q>, IndexPath<'r>)> {
    let conjuncts = match resolved {
        ResolvedFilter::All(children) => children.as_slice(),
        ResolvedFilter::Any(_) | ResolvedFilter::Term(_) => from_ref(resolved),
    };
    conjuncts
        .iter()
        .filter_map(|conjunct| match conjunct {
            ResolvedFilter::Term(term) => IndexPath::of(term).map(|path| (term, path)),
            ResolvedFilter::All(_) | ResolvedFilter::Any(_) => None,
        })
        .collect()
}

/// The candidates of `term` read along `path` in the branch `rows` names, and
/// what the census says of how many there are.
fn keyed<'q>(term: &ResolvedTerm<'q>, path: IndexPath<'_>, rows: &EntityRowRefs, census: CensusCount) -> Option<KeyedCandidates<'q>> {
    path.candidates(term, rows).map(|TermRead { select, read, entries }| KeyedCandidates {
        term: term.term(),
        select,
        read,
        entries,
        census,
    })
}

/// What the index path reads for one term.
struct TermRead {
    /// Every candidate.
    select: SelectStatement,
    /// How one candidate is read.
    read: CandidateRead,
    /// The index entries bounding the candidates, for a read a B-tree yields.
    entries: Option<SelectStatement>,
}

/// The index a term's candidates are read through, with the parts of the term
/// the read is built from.
#[derive(Debug, Clone, Copy)]
enum IndexPath<'t> {
    /// Inward from the linked entities the inner term keeps, across the term's
    /// one hop.
    Inward(&'t ResolvedHop),
    /// The carriers of the attribute's name, each probed for a standing
    /// instance.
    Carriers(AttributeNameKey),
    /// The attribute's rows holding the operand as their own value.
    OwnValueEquality(AttributeNameKey, &'t Operand),
    /// The rows whose sub-attribute tree holds the operand at the term's name
    /// path.
    SubAttributeEquality(&'t Operand),
    /// A range of a typed value index under an ordering or a range on the
    /// attribute's own value.
    Ordering(AttributeNameKey, &'t ScalarTest),
    /// The attribute's rows whose String target matches the pattern.
    Pattern(AttributeNameKey, &'t Pattern),
}

impl<'t> IndexPath<'t> {
    /// The index path of `term`, `None` when no index answers it.
    ///
    /// A hop is read inward only when an index answers its inner term on the
    /// entities it links: the inward read starts at the linked entities the
    /// inner term keeps, so an inner term no index answers is tested on every
    /// Entity of the tenant before the first candidate. An equality with
    /// several operands on an own value is answered there too, each operand
    /// through the indexes one operand is read through. Only a term read on
    /// its own entity needs one operand, whose index entries bound its
    /// candidates.
    fn of(term: &'t ResolvedTerm<'_>) -> Option<IndexPath<'t>> {
        if term.hops().is_empty() {
            return IndexPath::at_attribute(term);
        }
        inward_hop(term)
            .filter(|_| IndexPath::at_attribute(term).is_some() || several_own_values(term))
            .map(IndexPath::Inward)
    }

    /// The index path of `term`'s test on the Entity its path reaches, past
    /// any hop, `None` when no index answers it there.
    ///
    /// A complement (`!=`, `!~=`) never narrows: an Entity holds when none of
    /// its values pass the test, which no index of passing values can
    /// enumerate. The key index answers an equality on a sub-attribute's own
    /// value.
    fn at_attribute(term: &'t ResolvedTerm<'_>) -> Option<IndexPath<'t>> {
        let reading: &'t TermReading = term.term();
        let value = match reading.test() {
            Test::Exists => return own_value_attribute(term).map(IndexPath::Carriers),
            Test::Value(value) => value,
        };
        match (value.test(), value.polarity()) {
            (ScalarTest::EqualsAny(operands), Polarity::Asserted) => match operands.as_slice() {
                [operand] => match own_value_attribute(term) {
                    Some(attribute) => Some(IndexPath::OwnValueEquality(attribute, operand)),
                    None => (!reading.sub_attributes().is_empty() && matches!(reading.terminal(), Terminal::OwnValue))
                        .then_some(IndexPath::SubAttributeEquality(operand)),
                },
                [] | [_, _, ..] => None,
            },
            (ScalarTest::Ordered { .. } | ScalarTest::Within(_), Polarity::Asserted) => match index_order(value.test()) {
                OperandOrder::Indexed => own_value_attribute(term).map(|attribute| IndexPath::Ordering(attribute, value.test())),
                OperandOrder::Unindexed => None,
            },
            (ScalarTest::Matches(pattern), Polarity::Asserted) => own_value_attribute(term).map(|attribute| IndexPath::Pattern(attribute, pattern)),
            (ScalarTest::Unsatisfiable, Polarity::Asserted)
            | (
                ScalarTest::EqualsAny(_) | ScalarTest::Ordered { .. } | ScalarTest::Within(_) | ScalarTest::Matches(_) | ScalarTest::Unsatisfiable,
                Polarity::Complement,
            ) => None,
        }
    }

    /// How the path reads one candidate.
    const fn read(self) -> CandidateRead {
        match self {
            IndexPath::Inward(_) => CandidateRead::Linked,
            IndexPath::Carriers(_) => CandidateRead::Probed,
            IndexPath::OwnValueEquality(..) | IndexPath::SubAttributeEquality(_) | IndexPath::Pattern(..) => CandidateRead::Rechecked,
            IndexPath::Ordering(..) => CandidateRead::Ranged,
        }
    }

    /// The candidates of `term` read along the path in the branch `rows`
    /// names, and the index entries that bound them for a read a B-tree
    /// yields.
    fn candidates(self, term: &ResolvedTerm<'_>, rows: &EntityRowRefs) -> Option<TermRead> {
        let read = self.read();
        let unbounded = |select| TermRead { select, read, entries: None };
        let bounded = |BoundedCandidates { candidates, entries }| TermRead {
            select: candidates,
            read,
            entries: Some(entries),
        };
        match self {
            IndexPath::Inward(hop) => {
                let linked_keys = match IndexPath::at_attribute(term) {
                    Some(IndexPath::Pattern(attribute, pattern)) => pattern_candidates(attribute, pattern, rows),
                    Some(
                        IndexPath::Inward(_)
                        | IndexPath::Carriers(_)
                        | IndexPath::OwnValueEquality(..)
                        | IndexPath::SubAttributeEquality(_)
                        | IndexPath::Ordering(..),
                    )
                    | None => None,
                };
                hop_candidates(term, hop, rows, linked_keys).map(unbounded)
            }
            IndexPath::Carriers(attribute) => Some(unbounded(existence_candidates(attribute, rows))),
            IndexPath::OwnValueEquality(attribute, operand) => value_equality_candidates(attribute, operand, rows).map(bounded),
            IndexPath::SubAttributeEquality(operand) => Some(unbounded(equality_candidates(term, operand, rows))),
            IndexPath::Ordering(attribute, test) => ordering_candidates(attribute, test, rows).map(bounded),
            IndexPath::Pattern(attribute, pattern) => pattern_candidates(attribute, pattern, rows).map(unbounded),
        }
    }
}

/// The attribute whose own value `term` tests on the Entity its path reaches,
/// `None` when it tests a value below a sub-attribute or inside the value:
/// those are elements of an instance, which the indexes over a row's own
/// value do not read.
fn own_value_attribute(term: &ResolvedTerm<'_>) -> Option<AttributeNameKey> {
    let reading: &TermReading = term.term();
    (reading.sub_attributes().is_empty() && matches!(reading.terminal(), Terminal::OwnValue)).then(|| term.attribute())
}

/// Whether `term` asserts an equality with several operands on the own value
/// of the attribute its path reaches.
fn several_own_values(term: &ResolvedTerm<'_>) -> bool {
    let several = match term.term().test() {
        Test::Exists => false,
        Test::Value(value) => matches!(
            (value.test(), value.polarity()),
            (ScalarTest::EqualsAny(operands), Polarity::Asserted) if operands.len() > 1
        ),
    };
    several && own_value_attribute(term).is_some()
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_carriers::AttributeCarriers,
        entity_row_refs::EntityRowRefs,
        one_time_gate::CandidateBound,
        q_predicate::{
            keyed_term::{CandidateRead, CensusCount, KeyedConjuncts, keyable_conjuncts, keyed_candidates, keyed_conjuncts},
            lowered_filter::reading_of,
            resolved_filter::ResolvedFilter,
        },
        query_names::QueryNames,
    };
    use andromeda_ngsi_ld_query::{
        filter::{Filter, language_matching::LanguageMatching, reading::filter_reading::FilterReading},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::SelectStatement;

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("name", 2), ("source", 7), ("count", 9), ("observedOn", 11), ("hasTrip", 13)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    fn candidates(q: &str) -> Option<SelectStatement> {
        keyed_candidates(&reading_of(q), &EntityRowRefs::unaliased(None), &names(), |_| CandidateBound::Whole)
            .into_iter()
            .next()
            .map(|keyed| keyed.select)
    }

    fn read(q: &str) -> Option<CandidateRead> {
        keyed_candidates(&reading_of(q), &EntityRowRefs::unaliased(None), &names(), |_| CandidateBound::Whole)
            .into_iter()
            .next()
            .map(|keyed| keyed.read)
    }

    /// A trigram or key match is rechecked against the value; a range of the
    /// typed value index is a match as it is read; a carrier of the name is
    /// probed for a standing instance.
    #[test]
    fn each_term_states_what_reading_one_candidate_costs() {
        for (q, expected) in [
            (
                "\"https://example.com/name\".\"https://example.com/source\"==\"sensor-43\"",
                CandidateRead::Rechecked,
            ),
            ("\"https://example.com/name\"~=\"text-71.*\"", CandidateRead::Rechecked),
            ("\"https://example.com/observedOn\">2024-01-15T12:00:00Z", CandidateRead::Ranged),
            ("\"https://example.com/observedOn\"==2024-01-01..2024-02-01", CandidateRead::Ranged),
            ("\"https://example.com/count\"", CandidateRead::Probed),
            ("\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"", CandidateRead::Linked),
            ("\"https://example.com/count\"==1", CandidateRead::Rechecked),
            ("\"https://example.com/name\"==\"x\"", CandidateRead::Rechecked),
            ("\"https://example.com/count\">1", CandidateRead::Ranged),
            ("\"https://example.com/count\"==1..5", CandidateRead::Ranged),
        ] {
            assert_eq!(read(q), Some(expected), "{q}");
        }
    }

    #[test]
    fn only_an_own_value_equality_or_an_ordering_has_index_entries() {
        let entries = |q: &str| {
            keyed_candidates(&reading_of(q), &EntityRowRefs::unaliased(None), &names(), |_| CandidateBound::Whole)
                .into_iter()
                .next()
                .and_then(|keyed| keyed.entries)
        };
        for (index, q) in ["\"https://example.com/name\"==\"x\"", "\"https://example.com/count\"==1..5"]
            .into_iter()
            .enumerate()
        {
            let statement = entries(q).unwrap_or_else(|| panic!("entries: {q}"));
            assert_statement_snapshot!(
                format!("keyed-term-only-an-own-value-equality-or-an-ordering-has-index-entries-{}", index + 1),
                statement
            );
        }
        for q in [
            "\"https://example.com/name\".\"https://example.com/source\"==\"sensor-43\"",
            "\"https://example.com/name\"~=\"text-71.*\"",
            "\"https://example.com/count\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"",
        ] {
            assert!(entries(q).is_none(), "{q}");
        }
    }

    #[test]
    fn the_candidate_statement_reads_every_candidate() {
        for (index, q) in [
            "\"https://example.com/name\".\"https://example.com/source\"==\"sensor-43\"",
            "\"https://example.com/name\"~=\"text-71.*\"",
            "\"https://example.com/observedOn\">2024-01-15T12:00:00Z",
            "\"https://example.com/observedOn\"==2024-01-01..2024-02-01",
            "\"https://example.com/count\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"",
            "\"https://example.com/count\"==1",
            "\"https://example.com/count\">1",
        ]
        .into_iter()
        .enumerate()
        {
            let statement = candidates(q).unwrap_or_else(|| panic!("keyed: {q}"));
            assert_statement_snapshot!(format!("keyed-term-the-candidate-statement-reads-every-candidate-{}", index + 1), statement);
        }
    }

    #[test]
    fn a_term_inside_a_disjunction_is_not_keyed() {
        for q in [
            "\"https://example.com/name\"~=\"a.*\"|\"https://example.com/count\"==1",
            "\"https://example.com/name\".\"https://example.com/source\"==\"s\"|\"https://example.com/count\"==1",
            "\"https://example.com/observedOn\">2024-01-15|\"https://example.com/count\"==1",
            "\"https://example.com/count\"|\"https://example.com/name\"==\"x\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"|\"https://example.com/count\"==1",
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }

    #[test]
    fn the_first_keyed_conjunct_is_the_one_the_index_answers() {
        let statement = candidates(
            "\"https://example.com/count\"!=1;\"https://example.com/name\"~=\"text-71.*\";\"https://example.com/name\".\"https://example.com/source\"==\"s\"",
        )
        .expect("keyed");
        assert_statement_snapshot!("keyed-term-the-first-keyed-conjunct-is-the-one-the-index-answers", statement);
    }

    #[test]
    fn an_existence_conjunct_is_keyed_after_an_unkeyed_one() {
        let statement = candidates("\"https://example.com/count\"!=1;\"https://example.com/name\"").expect("keyed");
        assert_statement_snapshot!("keyed-term-an-existence-conjunct-is-keyed-after-an-unkeyed-one", statement);
    }

    #[test]
    fn a_hop_conjunct_is_keyed_after_an_unkeyed_one() {
        let statement = candidates("\"https://example.com/count\"!=1;\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"").expect("keyed");
        assert_statement_snapshot!("keyed-term-a-hop-conjunct-is-keyed-after-an-unkeyed-one", statement);
    }

    #[test]
    fn a_date_ordering_conjunct_is_keyed_after_an_unkeyed_one() {
        let statement = candidates("\"https://example.com/count\"!=1;\"https://example.com/observedOn\"<2024-01-15").expect("keyed");
        assert_statement_snapshot!("keyed-term-a-date-ordering-conjunct-is-keyed-after-an-unkeyed-one", statement);
    }

    #[test]
    fn a_term_no_index_answers_is_not_keyed() {
        for q in [
            "\"https://example.com/count\"!=1",
            "\"https://example.com/count\"==1,2",
            "\"https://example.com/count\"!=1..5",
            "\"https://example.com/name\"!~=\"text-71.*\"",
            "\"https://example.com/name\">\"m\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}!=\"x\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/count\".\"https://example.com/source\"}==1..5",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}>\"m\"",
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }

    /// The names of the census tests: `count` (key 9) and `name` (key 2).
    const COUNT_AND_NAME: &str = "\"https://example.com/count\";\"https://example.com/name\"~=\"text-.*\"";

    /// The attributes of the conjuncts read for `q` in normal form, in the
    /// order the page reads them, under the census `counts` and a bound of
    /// 1 000 for every read.
    fn keyed_attributes(q: &str, counts: &[(i32, u64)]) -> Vec<String> {
        let mut names = names();
        let read: Vec<AttributeNameKey> = counts.iter().map(|(key, _)| AttributeNameKey::from(*key)).collect();
        names.carriers = AttributeCarriers::new(&read, counts.iter().map(|(key, count)| (AttributeNameKey::from(*key), *count)));
        let reading = FilterReading::of(
            &EXAMPLE_NAMESPACE
                .expanded(q.parse::<Filter<Written>>().expect("the filter parses"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        );
        keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names, |_| CandidateBound::AtMost(1000))
            .into_iter()
            .map(|keyed| keyed.term.attribute().as_str().to_owned())
            .collect()
    }

    /// The census bounds a conjunct's candidates by the instances of the
    /// attribute it is read through, so a count within the bound is answered
    /// by the index whole, and read alone ahead of the canonical first
    /// conjunct, whose count is past it.
    #[test]
    fn a_count_within_its_bound_is_read_alone_ahead_of_the_canonical_first_conjunct() {
        assert_eq!(keyed_attributes(COUNT_AND_NAME, &[(9, 100_000), (2, 50)]), ["https://example.com/name"]);
    }

    #[test]
    fn of_two_counts_within_their_bounds_the_smaller_is_read_alone() {
        assert_eq!(keyed_attributes(COUNT_AND_NAME, &[(9, 10), (2, 500)]), ["https://example.com/count"]);
        assert_eq!(keyed_attributes(COUNT_AND_NAME, &[(9, 500), (2, 10)]), ["https://example.com/name"]);
    }

    /// A count past the bound says nothing of how few Entities a value test
    /// keeps, so every conjunct is read in canonical order.
    #[test]
    fn with_no_count_within_its_bound_every_conjunct_is_read_in_canonical_order() {
        let canonical = ["https://example.com/count", "https://example.com/name"];
        assert_eq!(keyed_attributes(COUNT_AND_NAME, &[(9, 5000), (2, 5000)]), canonical);
        assert_eq!(keyed_attributes(COUNT_AND_NAME, &[]), canonical);
    }

    /// An unkeyable conjunct (`!=`) is not read; the others come in
    /// canonical order, unless a census count fits.
    #[test]
    fn the_keyable_conjuncts_come_in_the_order_the_page_tries_them() {
        let q = "\"https://example.com/name\"~=\"text-.*\";\"https://example.com/count\">1;\"https://example.com/source\"!=\"x\";\"https://example.com/observedOn\"==true";
        assert_eq!(
            keyed_attributes(q, &[]),
            ["https://example.com/count", "https://example.com/name", "https://example.com/observedOn"]
        );
        assert_eq!(keyed_attributes(q, &[(9, 50)]), ["https://example.com/count"]);
    }

    /// A hop's candidates are read whole, so it always answers and no
    /// conjunct after it is read: of `count`, the hop and `observedOn` in
    /// canonical order, the page reads the first two.
    #[test]
    fn no_conjunct_is_read_after_one_read_whole() {
        let reading = reading_of(
            "\"https://example.com/count\">1;\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\";\"https://example.com/observedOn\">2024-01-15T12:00:00Z",
        );
        let page = |read| match read {
            CandidateRead::Linked => CandidateBound::Whole,
            CandidateRead::Rechecked | CandidateRead::Ranged | CandidateRead::Probed => CandidateBound::AtMost(1000),
        };
        let every = |_| CandidateBound::AtMost(1000);
        let reads = |bound: &dyn Fn(CandidateRead) -> CandidateBound| -> Vec<CandidateRead> {
            keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names(), bound)
                .into_iter()
                .map(|keyed| keyed.read)
                .collect()
        };
        assert_eq!(reads(&every), [CandidateRead::Ranged, CandidateRead::Linked, CandidateRead::Ranged]);
        assert_eq!(reads(&page), [CandidateRead::Ranged, CandidateRead::Linked]);
    }

    #[test]
    fn the_census_is_read_only_when_two_conjuncts_contend() {
        let reading = |q: &str| {
            FilterReading::of(
                &EXAMPLE_NAMESPACE
                    .expanded(q.parse::<Filter<Written>>().expect("the filter parses"))
                    .expect("the names expand"),
                LanguageMatching::TagEquality,
            )
        };
        assert_eq!(
            keyed_conjuncts(&reading(COUNT_AND_NAME), &names()),
            KeyedConjuncts::Contended(vec![AttributeNameKey::from(2), AttributeNameKey::from(9)])
        );
        assert_eq!(keyed_conjuncts(&reading("\"https://example.com/count\""), &names()), KeyedConjuncts::Single);
        assert_eq!(
            keyed_conjuncts(&reading("\"https://example.com/count\"|\"https://example.com/name\"~=\"x\""), &names()),
            KeyedConjuncts::Unkeyed,
            "a disjunction offers no conjunct"
        );
    }

    /// A conjunct read alone because the census fits it to the bound is known
    /// to answer; the conjuncts read in canonical order are not.
    #[test]
    fn a_conjunct_the_census_fits_is_marked_as_answering() {
        let reading = FilterReading::of(
            &EXAMPLE_NAMESPACE
                .expanded(COUNT_AND_NAME.parse::<Filter<Written>>().expect("the filter parses"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        );
        let census = |counts: &[(i32, u64)]| -> Vec<CensusCount> {
            let mut names = names();
            let read: Vec<AttributeNameKey> = counts.iter().map(|(key, _)| AttributeNameKey::from(*key)).collect();
            names.carriers = AttributeCarriers::new(&read, counts.iter().map(|(key, count)| (AttributeNameKey::from(*key), *count)));
            keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names, |_| CandidateBound::AtMost(1000))
                .into_iter()
                .map(|keyed| keyed.census)
                .collect()
        };
        assert_eq!(census(&[(2, 40), (9, 100_000)]), [CensusCount::WithinBound]);
        assert_eq!(census(&[(2, 4_000), (9, 100_000)]), [CensusCount::Unbounded, CensusCount::Unbounded]);
    }

    #[test]
    fn every_conjunct_an_index_path_is_found_for_builds_the_read_its_path_names() {
        let names = names();
        for q in [
            "\"https://example.com/name\".\"https://example.com/source\"==\"sensor-43\"",
            "\"https://example.com/name\"~=\"text-71.*\"",
            "\"https://example.com/observedOn\">2024-01-15T12:00:00Z",
            "\"https://example.com/observedOn\"<=2024-01-15",
            "\"https://example.com/observedOn\">12:00:00Z",
            "\"https://example.com/observedOn\"==2024-01-01..2024-02-01",
            "\"https://example.com/count\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\"}",
            "\"https://example.com/hasTrip\"{\"https://example.com/count\"}>1",
            "\"https://example.com/hasTrip\"{\"https://example.com/name\".\"https://example.com/source\"}==\"sensor-43\"",
            "\"https://example.com/count\"==1",
            "\"https://example.com/name\"==\"x\"",
            "\"https://example.com/count\">1",
            "\"https://example.com/count\"==1..5",
            "\"https://example.com/name\"==\"x\";\"https://example.com/count\">1;\"https://example.com/count\";\"https://example.com/name\"!=\"y\"",
        ] {
            let reading = reading_of(q);
            let resolved = ResolvedFilter::of(&reading, &names).unwrap_or_else(|| panic!("resolved: {q}"));
            let keyable = keyable_conjuncts(&resolved);
            assert!(!keyable.is_empty(), "{q}");
            for (term, path) in &keyable {
                let built = path.candidates(term, &EntityRowRefs::unaliased(None)).unwrap_or_else(|| panic!("built: {q}"));
                assert_eq!(built.read, path.read(), "{q}");
            }
            let read = keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names, |_| CandidateBound::AtMost(1000));
            assert_eq!(read.len(), keyable.len(), "{q}");
        }
    }

    /// The value indexes answer each operand of the inner term on the linked
    /// entities, so the hop is read inward from those its operands keep.
    #[test]
    fn a_hop_whose_inner_term_lists_several_values_is_read_inward() {
        let names = names();
        let reading = reading_of("\"https://example.com/hasTrip\"{\"https://example.com/name\"}==\"x\",\"y\"");
        let keyed = keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names, |_| CandidateBound::Whole);
        assert_eq!(keyed.iter().map(|keyed| keyed.read).collect::<Vec<_>>(), vec![CandidateRead::Linked]);
        assert_eq!(keyed_conjuncts(&reading, &names), KeyedConjuncts::Single);
        assert_statement_snapshot!(
            "keyed-term-a-hop-whose-inner-term-lists-several-values-is-read-inward",
            keyed.into_iter().next().map(|keyed| keyed.select).expect("keyed")
        );
    }

    /// A pattern's readings form one disjunction no index answers whole, so
    /// the hop reads the linked entities its pattern's own read offers, each
    /// tested by its key for the inner term.
    #[test]
    fn a_hop_whose_inner_term_is_a_pattern_starts_at_the_linked_entities_its_pattern_read_offers() {
        let statement = candidates("\"https://example.com/hasTrip\"{\"https://example.com/name\"}~=\"^x.*\"").expect("keyed");
        assert_statement_snapshot!(
            "keyed-term-a-hop-whose-inner-term-is-a-pattern-starts-at-the-linked-entities-its-pattern-read-offers",
            statement
        );
    }

    #[test]
    fn a_complement_a_text_ordering_a_further_hop_or_several_operands_has_no_index_path() {
        let names = names();
        for q in [
            "\"https://example.com/name\"!=\"x\"",
            "\"https://example.com/name\">\"x\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/hasTrip\"{\"https://example.com/name\"}}==\"x\"",
            "\"https://example.com/count\"==1,2",
        ] {
            let reading = reading_of(q);
            let resolved = ResolvedFilter::of(&reading, &names).unwrap_or_else(|| panic!("resolved: {q}"));
            assert!(keyable_conjuncts(&resolved).is_empty(), "{q}");
            assert!(
                keyed_candidates(&reading, &EntityRowRefs::unaliased(None), &names, |_| CandidateBound::AtMost(1000)).is_empty(),
                "{q}"
            );
            assert_eq!(keyed_conjuncts(&reading, &names), KeyedConjuncts::Unkeyed, "{q}");
        }
    }
}
