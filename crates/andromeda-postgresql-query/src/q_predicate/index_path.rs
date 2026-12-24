//! The index a keyed Query Term's candidates are read through, and what that
//! read yields: the candidate statement, how one candidate is read, and the
//! index entries bounding them for a read a B-tree yields.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        keyed_branches::BoundedCandidates,
        keyed_existence::existence_candidates,
        keyed_hop::{hop_candidates, inward_hop},
        keyed_ordering::{OperandOrder, index_order, ordering_candidates},
        keyed_pattern::pattern_candidates,
        keyed_target::target_candidates,
        keyed_term::{AccessPath, CandidateRead},
        keyed_value_equality::value_equality_candidates,
        resolved_filter::{ResolvedHop, ResolvedTerm},
        sub_attribute::keyed_equality::equality_candidates,
    },
};
use andromeda_ngsi_ld_query::{
    filter::reading::{
        operand::Operand,
        scalar_test::ScalarTest,
        source_held_targets::NamedTargets,
        term_reading::{TermReading, Test},
        terminal::Terminal,
        value_test::Polarity,
    },
    pattern::Pattern,
};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;

/// What the index path reads for one term.
pub(crate) struct TermRead {
    /// Every candidate.
    pub(crate) select: SelectStatement,
    /// How one candidate is read.
    pub(crate) read: CandidateRead,
    /// The index entries bounding the candidates, for a read a B-tree yields.
    pub(crate) entries: Option<SelectStatement>,
}

/// The index a term's candidates are read through, with the parts of the term
/// the read is built from.
#[derive(Debug, Clone, Copy)]
pub(crate) enum IndexPath<'t> {
    /// Inward from the linked entities the inner term keeps, across the term's
    /// one hop.
    Inward(&'t ResolvedHop<'t>),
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
    /// The instances of the Relationship that reach one of the entities judged
    /// by what context sources hold of them.
    Targets(AttributeNameKey, &'t NamedTargets),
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
    pub(crate) fn of(term: &'t ResolvedTerm<'_>) -> Option<IndexPath<'t>> {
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
            Test::Names(targets) => return own_value_attribute(term).map(|attribute| IndexPath::Targets(attribute, targets)),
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

    /// Whether the path stays the same whatever is bound to `term`, the term
    /// it was found for: a B-tree over the compared column, an own value's
    /// or, across a hop, the linked entity's, where an equality with several
    /// operands reads one such B-tree per operand. A hop that passes over
    /// entities compares each linked entity with every one of these, which only a
    /// plan holding their identifiers looks up by a hash.
    pub(crate) fn access(self, term: &ResolvedTerm<'_>) -> AccessPath {
        match self {
            IndexPath::OwnValueEquality(..) | IndexPath::Ordering(..) => AccessPath::Fixed,
            IndexPath::Carriers(_) | IndexPath::SubAttributeEquality(_) | IndexPath::Pattern(..) | IndexPath::Targets(..) => AccessPath::ByValue,
            IndexPath::Inward(hop) if hop.guard().passed_over().is_some() => AccessPath::ByValue,
            IndexPath::Inward(_) => match IndexPath::at_attribute(term) {
                Some(inner) => inner.access(term),
                None if several_own_values(term) => AccessPath::Fixed,
                None => AccessPath::ByValue,
            },
        }
    }

    /// How the path reads one candidate.
    pub(crate) const fn read(self) -> CandidateRead {
        match self {
            IndexPath::Inward(_) | IndexPath::Targets(..) => CandidateRead::Linked,
            IndexPath::Carriers(_) => CandidateRead::Probed,
            IndexPath::OwnValueEquality(..) | IndexPath::SubAttributeEquality(_) | IndexPath::Pattern(..) => CandidateRead::Rechecked,
            IndexPath::Ordering(..) => CandidateRead::Ranged,
        }
    }

    /// The candidates of `term` read along the path in the branch `rows`
    /// names, and the index entries that bound them for a read a B-tree
    /// yields.
    pub(crate) fn candidates(self, term: &ResolvedTerm<'_>, rows: &EntityRowRefs) -> Option<TermRead> {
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
                        | IndexPath::Ordering(..)
                        | IndexPath::Targets(..),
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
            IndexPath::Targets(attribute, targets) => target_candidates(attribute, targets, rows).map(unbounded),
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
        Test::Exists | Test::Names(_) => false,
        Test::Value(value) => matches!(
            (value.test(), value.polarity()),
            (ScalarTest::EqualsAny(operands), Polarity::Asserted) if operands.len() > 1
        ),
    };
    several && own_value_attribute(term).is_some()
}
