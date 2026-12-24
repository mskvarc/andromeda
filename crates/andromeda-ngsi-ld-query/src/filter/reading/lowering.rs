//! Lowering a parsed `q` filter to its reading (clause 4.9).
//!
//! Outside the grammar, the serialiser and term expansion, this is the only
//! code that reads the variants of [`QueryTerm`], [`EqualityValue`] and
//! [`Scalar`]: every clause 4.9 decision a Query Term needs is taken here
//! once, and the executions read the result.
//!
//! The path. A hop becomes a [`Hop`], outermost first. Clause 4.9 makes each
//! name after the first "a (sub)Property or (sub)Relationship", so every `.`
//! segment names a sub-attribute, except that a last one naming an instance
//! member is that member, unless a trailing group follows it: such a member's
//! value is a String or a `DateTime`, which has no member a `MemberExpression`
//! could reach, so "the target element shall be considered as non-existent".
//! A member named anywhere else is a sub-attribute name no Attribute carries,
//! since clause 4.5.1 bars the Core Context's non-reified Properties as
//! Attribute names, and a family's value member is no (sub)Property at all.
//! No trailing group and `[*]` read the instance's own value.
//!
//! The test. `!=` is the complement of `==` over every kind and `!~=` the
//! complement of `~=` over Strings, so no unequal comparison exists. A range
//! whose bounds are of two kinds holds for no target: clause 4.9 defines no
//! interval between values of two data types. A text operand of `==` or `!=`,
//! alone or in a value list, that RFC 3986 section 6 normalises to another
//! spelling is a [`UriOperand`]: the stored and forwarded filter keeps what the
//! client wrote, and the reading holds both spellings.

use crate::{
    filter::{
        Filter,
        attribute_path::AttributePath,
        equality_value::EqualityValue,
        instance_metadata::InstanceMetadata,
        language_matching::LanguageMatching,
        query_term::{QueryTerm, SetMembership},
        reading::{
            filter_reading::FilterReading,
            hop::Hop,
            interval::Interval,
            operand::Operand,
            scalar_test::ScalarTest,
            term_reading::{TermReading, Test},
            terminal::Terminal,
            uri_operand::UriOperand,
            value_test::{Polarity, ValueTest},
        },
        scalar::Scalar,
        target_language::LanguageSelector,
        trailing_group::TrailingGroup,
        value_path::ValuePath,
    },
    name_stage::Expanded,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, identifier::Identifier};

impl FilterReading {
    /// The reading of a parsed, expanded filter as written, term for term, its
    /// target languages selecting languageMap keys by `matching`: what the
    /// normal form is taken of.
    #[must_use]
    pub fn lowered(filter: &Filter<Expanded>, matching: LanguageMatching) -> FilterReading {
        match filter {
            Filter::And(filters) => FilterReading::All(filters.iter().map(|filter| FilterReading::lowered(filter, matching)).collect()),
            Filter::Or(filters) => FilterReading::Any(filters.iter().map(|filter| FilterReading::lowered(filter, matching)).collect()),
            Filter::Term(term) => FilterReading::Term(Box::new(TermReading::of(term, matching))),
        }
    }

    /// The reading of a parsed, expanded `csf` filter as written, term for
    /// term: what the normal form of a Context Source filter is taken of.
    ///
    /// A `csf` keeps the names below a Context Source Property as its client
    /// wrote them, so a last one naming an instance member does so by the core
    /// `@context` term clause 4.5.2.2 writes the member by (`tier.unitCode`),
    /// not by the IRI an Entity filter expands it to, and is that member: the
    /// core `@context` is protected, so the term names it under every
    /// `@context`. Before a trailing group it stays a sub-attribute name, as
    /// the IRI does.
    #[must_use]
    pub fn lowered_context_source_filter(filter: &Filter<Expanded>) -> FilterReading {
        FilterReading::lowered(filter, LanguageMatching::TagEquality).ending_on_member_terms()
    }

    /// The reading with every term whose last sub-attribute is an instance
    /// member's core `@context` term ending on that member.
    fn ending_on_member_terms(self) -> FilterReading {
        match self {
            FilterReading::All(children) => FilterReading::All(children.into_iter().map(FilterReading::ending_on_member_terms).collect()),
            FilterReading::Any(children) => FilterReading::Any(children.into_iter().map(FilterReading::ending_on_member_terms).collect()),
            FilterReading::Term(term) => FilterReading::Term(Box::new(term.ending_on_member_term())),
        }
    }

    /// The reading of an Entity that carries at least one of `attributes`,
    /// which `attrs` asks for, "a synonym for a combination of the pick and q
    /// members" (clause 5.2.23): a disjunction of their existence terms, in
    /// normal form, so each name is one term and a single name is that term
    /// alone. With no name it is a disjunction no Entity satisfies.
    #[must_use]
    pub fn carrying_any(attributes: impl IntoIterator<Item = AttributeIri>) -> FilterReading {
        FilterReading::Any(
            attributes
                .into_iter()
                .map(|attribute| {
                    FilterReading::Term(Box::new(TermReading {
                        hops: Vec::new(),
                        attribute,
                        sub_attributes: Vec::new(),
                        terminal: Terminal::OwnValue,
                        test: Test::Exists,
                    }))
                })
                .collect(),
        )
        .normal_form()
    }
}

impl TermReading {
    /// The reading of one parsed, expanded Query Term, its target language
    /// selecting languageMap keys by `matching`.
    #[must_use]
    pub fn of(term: &QueryTerm<Expanded>, matching: LanguageMatching) -> TermReading {
        let (hops, local) = hops_to_local(term.path());
        let (sub_attributes, terminal) = local_reading(local, matching);
        TermReading {
            hops,
            attribute: local.attribute.clone(),
            sub_attributes,
            terminal,
            test: test_of(term),
        }
    }

    /// The reading of the Query Term that holds `path` alone, which asks for its
    /// target element, a target language selecting languageMap keys by
    /// `matching`.
    #[must_use]
    pub fn of_path(path: &ValuePath<Expanded>, matching: LanguageMatching) -> TermReading {
        let (sub_attributes, terminal) = local_reading(path, matching);
        TermReading {
            hops: Vec::new(),
            attribute: path.attribute.clone(), // clone: the reading outlives the path it is taken of
            sub_attributes,
            terminal,
            test: Test::Exists,
        }
    }

    /// The term ending on the instance member its last sub-attribute names by
    /// the member's core `@context` term, when the path ends there; the term
    /// as it is otherwise.
    fn ending_on_member_term(mut self) -> TermReading {
        if matches!(self.terminal, Terminal::OwnValue)
            && let Some(member) = self.sub_attributes.last().and_then(InstanceMetadata::termed)
        {
            self.sub_attributes.pop();
            self.terminal = Terminal::InstanceMember(member);
        }
        self
    }
}

/// The hops of an attribute path, outermost first, and the value path it ends
/// on.
fn hops_to_local(path: &AttributePath<Expanded>) -> (Vec<Hop>, &ValuePath<Expanded>) {
    let mut hops = Vec::new();
    let mut current = path;
    loop {
        match current {
            AttributePath::Local(local) => return (hops, local),
            AttributePath::Linked {
                relationship,
                guard_types,
                inner,
            } => {
                hops.push(Hop {
                    relationship: relationship.clone(),
                    guard_types: guard_types.clone(), // clone: the reading owns the guard the filter keeps
                    passed_over: None,
                });
                current = inner;
            }
        }
    }
}

/// The sub-attributes a value path walks and what it ends on.
fn local_reading(path: &ValuePath<Expanded>, matching: LanguageMatching) -> (Vec<AttributeName>, Terminal) {
    match path.ending_member() {
        Some((member, above)) => (above.to_vec(), Terminal::InstanceMember(member)),
        None => (path.sub_attributes.clone(), trailing_group_terminal(path, matching)),
    }
}

/// What a path's trailing group ends on at the instance it reaches.
fn trailing_group_terminal(path: &ValuePath<Expanded>, matching: LanguageMatching) -> Terminal {
    match &path.trailing {
        None | Some(TrailingGroup::AllLanguages) => Terminal::OwnValue,
        Some(TrailingGroup::Language(language)) => Terminal::Language {
            language: language.clone(),
            matching,
        },
        Some(TrailingGroup::Members(members)) => match path.target_language() {
            Some(LanguageSelector::Tag(tag)) => Terminal::ByFamily {
                language: tag.to_owned_tag(),
                matching,
                members: members.clone(),
            },
            Some(LanguageSelector::Range(_)) | None => Terminal::Members(members.clone()),
        },
    }
}

/// What a Query Term asks of its target.
fn test_of(term: &QueryTerm<Expanded>) -> Test {
    match term {
        QueryTerm::Exists(_) => Test::Exists,
        QueryTerm::Equality { membership, value, .. } => Test::Value(ValueTest::new(equality_test(value), equality_polarity(*membership))),
        QueryTerm::Ordering { operator, value, .. } => Test::Value(ValueTest::new(
            ScalarTest::Ordered {
                relation: operator.relation(),
                operand: Operand::from(value),
            },
            Polarity::Asserted,
        )),
        QueryTerm::MatchPattern { pattern, .. } => Test::Value(ValueTest::new(ScalarTest::Matches(pattern.clone()), Polarity::Asserted)),
        QueryTerm::NotMatchPattern { pattern, .. } => Test::Value(ValueTest::new(ScalarTest::Matches(pattern.clone()), Polarity::Complement)),
    }
}

/// The comparison `==` and `!=` make with a value, a value list or a range.
fn equality_test(value: &EqualityValue) -> ScalarTest {
    match value {
        EqualityValue::Scalar(scalar) => ScalarTest::EqualsAny(vec![equality_operand(scalar)]),
        EqualityValue::ValueList(values) => ScalarTest::EqualsAny(values.iter().map(equality_operand).collect()),
        EqualityValue::Range { min, max } => Interval::new(Operand::from(min), Operand::from(max)).map_or(ScalarTest::Unsatisfiable, ScalarTest::Within),
    }
}

/// The operand `==` and `!=` compare with `scalar`.
///
/// A text that parses as a URI the write path would store in another
/// spelling, the RFC 3986 section 6.2.2 and 6.2.3 normalisation `Identifier`
/// applies, compares in both: clause 4.9 asks that "URI comparison should be
/// performed so that the number of false negatives is minimized".
fn equality_operand(scalar: &Scalar) -> Operand {
    let (Scalar::Str(written) | Scalar::Uri(written)) = scalar else {
        return Operand::from(scalar);
    };
    match written.parse::<Identifier>() {
        Ok(parsed) if parsed.as_str() != written => Operand::Uri(UriOperand::new(written.clone(), parsed)),
        Ok(_) | Err(_) => Operand::from(scalar),
    }
}

/// `==` asserts its test and `!=` its complement.
const fn equality_polarity(membership: SetMembership) -> Polarity {
    match membership {
        SetMembership::Within => Polarity::Asserted,
        SetMembership::Outside => Polarity::Complement,
    }
}
