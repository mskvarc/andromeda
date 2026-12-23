//! Where the target element of a local `q` path is held, in current state or
//! in history.
//!
//! A top-level attribute instance is a `current_attributes` or an
//! `attribute_history` row, and its sub-attribute tree is the row's
//! `sub_attributes`, an array whose elements name their parent by position (0
//! for the instance itself). A path `a.b.c` is therefore the row of `a` and a
//! chain of two elements, `b` under the instance and `c` under `b`. The chain
//! is rechecked inline, one unnest of the array per level joined to the level
//! above by the parent position, so the recheck costs no function call per
//! row.
//!
//! An element of current state past its clause 4.22 `expiresAt` holds nothing,
//! like a row. A history row records an instance as it was, and neither it nor
//! its elements are read against expiry, which clause 4.22 places on the
//! storage of the Entity as it stands.

use crate::{
    q_predicate::{
        instance_row::{ElementLevel, InstanceRow, ProbedRow},
        resolved_filter::ResolvedTerm,
    },
    standing_instant::instant_of,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName};
use andromeda_postgresql_schema::current::SubAttribute;
use andromeda_postgresql_seaquery::unnest::{exists_in_positional_tree, first_in_positional_tree, first_read_in_positional_tree};
use andromeda_postgresql_stored_form::expiry::unexpired;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames, sub_attribute_key::path_hash::PathHash};
use sea_query::{Alias, Condition, Expr as SeaExpr, ExprTrait, SimpleExpr};
use std::borrow::Cow;

/// The `parent` an element under the top-level instance itself carries.
const INSTANCE_PARENT: i64 = 0;

/// The stored location of the instance a term's target element is, or is a
/// member of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementPath<'c> {
    /// The row the top-level instance is read from.
    pub row: ProbedRow,
    /// The dictionary key of the top-level attribute.
    pub attribute: AttributeNameKey,
    /// The dictionary key of each sub-attribute on the way down, outermost
    /// first; empty for the top-level instance itself.
    pub chain: Cow<'c, [AttributeNameKey]>,
}

impl<'c> ElementPath<'c> {
    /// The instance `term` addresses in the instances of `row`: its attribute
    /// and its sub-attributes, by the keys their names were resolved to.
    #[must_use]
    pub const fn of_resolved(term: &'c ResolvedTerm<'_>, row: ProbedRow) -> ElementPath<'c> {
        ElementPath {
            row,
            attribute: term.attribute(),
            chain: Cow::Borrowed(term.chain()),
        }
    }

    /// The instance of `attribute` reached through `sub_attributes`, outermost
    /// first, in the instances of `row`, or `None` when one of the names was
    /// never recorded.
    #[must_use]
    pub fn of_names(
        attribute: &AttributeIri,
        sub_attributes: &[AttributeName],
        row: ProbedRow,
        attributes: &ResolvedNames<AttributeName>,
    ) -> Option<ElementPath<'c>> {
        let attribute = attributes.get_str(attribute.as_str())?;
        let chain = sub_attributes.iter().map(|name| attributes.get(name)).collect::<Option<Vec<_>>>()?;
        Some(ElementPath {
            row,
            attribute,
            chain: Cow::Owned(chain),
        })
    }

    /// The instance whose value (or member) the term's target is: the row for
    /// an attribute or a member of it, else the last element of the chain.
    #[must_use]
    pub fn holder(&self) -> InstanceRow {
        match self.chain.len().checked_sub(1) {
            Some(last) => InstanceRow::Element(ElementLevel::at(last)),
            None => self.row.instance(),
        }
    }

    /// The hash of the name path the equality keys at the target element are
    /// salted with, the top-level attribute first.
    #[must_use]
    pub fn path_hash(&self) -> PathHash {
        self.chain.iter().fold(PathHash::ROOT.child(self.attribute), |path, name| path.child(*name))
    }

    /// The condition on a row of the attribute that holds when the target
    /// element exists and `value`, read on [`ElementPath::holder`], holds.
    ///
    /// A row's own value is tested on the row. A chain is unnested level by
    /// level, the first level under the instance (`parent = 0`) and each
    /// further one under the element above it.
    #[must_use]
    pub fn condition(&self, value: Condition) -> Condition {
        if self.chain.is_empty() {
            return value;
        }
        Condition::all().add(self.row.sub_attributes().is_not_null()).add(exists_in_positional_tree(
            self.row.sub_attributes(),
            &self.aliases(),
            &SubAttribute::Parent,
            self.chain_filter(value),
        ))
    }

    /// The first element, in written order, at the end of the chain of a row
    /// of the attribute, as a `sub_attribute` value; `None` for a path with no
    /// chain, whose target the row itself holds.
    #[must_use]
    pub fn first_element(&self) -> Option<SimpleExpr> {
        (!self.chain.is_empty()).then(|| {
            first_in_positional_tree(
                self.row.sub_attributes(),
                &self.aliases(),
                &SubAttribute::Parent,
                self.chain_filter(Condition::all()),
            )
        })
    }

    /// `read`, an expression over [`ElementPath::holder`], as an expression over
    /// the row: of the first element at the end of the chain, `NULL` where the
    /// row has none, and of the row itself for a path with no chain.
    #[must_use]
    pub fn read_of_first(&self, read: SimpleExpr) -> SimpleExpr {
        if self.chain.is_empty() {
            return read;
        }
        first_read_in_positional_tree(
            self.row.sub_attributes(),
            &self.aliases(),
            &SubAttribute::Parent,
            self.chain_filter(Condition::all()),
            read,
        )
    }

    /// The alias of each level of the chain.
    fn aliases(&self) -> Vec<Alias> {
        (0..self.chain.len()).map(|depth| ElementLevel::at(depth).alias()).collect()
    }

    /// The elements of the chain by name, standing in current state, the first
    /// one under the instance itself, and `value` on the last.
    fn chain_filter(&self, value: Condition) -> Condition {
        let named = self.chain.iter().enumerate().fold(Condition::all(), |named, (depth, key)| {
            let level = ElementLevel::at(depth);
            let named = named.add(SeaExpr::expr(level.field(SubAttribute::AttributeNameKey)).eq(key.get()));
            match self.row {
                ProbedRow::Current(standing) => named.add(unexpired(level.field(SubAttribute::ExpiresAt), instant_of(standing))),
                ProbedRow::History => named,
            }
        });
        let first = SeaExpr::expr(ElementLevel::at(0).field(SubAttribute::Parent)).eq(INSTANCE_PARENT);
        Condition::all().add(first).add(named).add(value)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        history_source::{HistoryBranch, HistoryOf},
        q_predicate::{
            history_window::HistoryWindow,
            instance_row::{ElementLevel, InstanceRow, ProbedRow},
            instance_scan::InstanceScan,
            lowered_filter::term_of,
            projection::compile,
            sub_attribute::element_path::ElementPath,
        },
        query_names::QueryNames,
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        filter::{
            Filter,
            instance_metadata::InstanceMetadata,
            language_matching::LanguageMatching,
            reading::{filter_reading::FilterReading, terminal::Terminal},
        },
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        standing_instant::StandingInstant,
        temporal::window::TimeInterval,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames, sub_attribute_key::path_hash::PathHash};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Condition, Expr as SeaExpr, Query, SelectStatement};

    fn names() -> ResolvedNames<AttributeName> {
        ResolvedNames::from_pairs(
            [("a", 2), ("b", 5), ("c", 9), ("speed", 11), ("accuracy", 12), ("method", 13)]
                .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
        )
    }

    fn element_path_in(q: &str, row: ProbedRow) -> Option<ElementPath<'static>> {
        let term = term_of(q);
        ElementPath::of_names(term.attribute(), term.sub_attributes(), row, &names())
    }

    fn element_path(q: &str) -> Option<ElementPath<'static>> {
        element_path_in(q, ProbedRow::Current(StandingInstant::WhenRead))
    }

    /// `q` compiled as a temporal query's, over the instances of an unbounded
    /// window.
    fn temporal(q: &str) -> SelectStatement {
        let window = HistoryWindow::builder()
            .branch(HistoryBranch::live())
            .of(HistoryOf::Entity(SeaExpr::col((Alias::new("e"), Alias::new("id")))))
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::Unbounded)
            .build();
        let names = QueryNames {
            attributes: names(),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        };
        let condition = compile(
            &FilterReading::lowered(
                &EXAMPLE_NAMESPACE
                    .expanded(q.parse::<Filter<Written>>().expect("parse q"))
                    .expect("the names expand"),
                LanguageMatching::TagEquality,
            ),
            &InstanceScan::History(&window),
            &names,
        );
        Query::select().cond_where(condition).to_owned()
    }

    #[test]
    fn a_path_resolves_to_its_attribute_and_chain() {
        let q = "\"https://example.com/a\".\"https://example.com/b\".\"https://example.com/c\"==3";
        let path = element_path(q).expect("resolved");
        assert_eq!(path.path_hash(), PathHash::of(&[2, 5, 9].map(AttributeNameKey::from)));
        assert_eq!(path.holder(), InstanceRow::Element(ElementLevel::at(1)));
        assert_eq!(term_of(q).terminal(), &Terminal::OwnValue);
    }

    #[test]
    fn a_path_ending_on_a_member_is_held_by_the_instance_above_it() {
        let q = "\"https://example.com/a\".\"https://uri.etsi.org/ngsi-ld/observedAt\">\"2024-01-01T00:00:00Z\"";
        let path = element_path(q).expect("resolved");
        assert_eq!(path.chain, Vec::new());
        assert_eq!(path.holder(), InstanceRow::Current);
        assert_eq!(term_of(q).terminal(), &Terminal::InstanceMember(InstanceMetadata::ObservedAt));
    }

    /// Every member the in-memory evaluator reads ends a path here too, so
    /// none of them is looked up as a sub-attribute name.
    #[test]
    fn every_instance_member_ends_a_path_on_the_instance_above_it() {
        for member in [
            InstanceMetadata::DatasetId,
            InstanceMetadata::ValueType,
            InstanceMetadata::ObjectType,
            InstanceMetadata::InstanceId,
        ] {
            let q = format!("\"https://example.com/a\".\"https://example.com/b\".\"{}\"", member.iri().as_str());
            let path = element_path(&q).expect("resolved");
            assert_eq!(term_of(&q).terminal(), &Terminal::InstanceMember(member), "{q}");
            assert_eq!(path.holder(), InstanceRow::Element(ElementLevel::at(0)), "{q}");
        }
    }

    /// Clause 4.9 evaluates a trailing group against the target value, which
    /// for an instance member is a String or a `DateTime` with no member, so
    /// the member is a sub-attribute name no instance was recorded under.
    #[test]
    fn a_member_before_a_trailing_group_ends_no_path_on_it() {
        assert_eq!(element_path("\"https://example.com/a\".\"https://uri.etsi.org/ngsi-ld/observedAt\"[x]"), None);
        assert_eq!(
            element_path("\"https://example.com/a\".\"https://uri.etsi.org/ngsi-ld/observedAt\"[x]!=\"y\""),
            None
        );
        let q = "\"https://example.com/a\".\"https://uri.etsi.org/ngsi-ld/observedAt\"[*]>\"2024-01-01T00:00:00Z\"";
        assert_eq!(element_path(q).expect("resolved").holder(), InstanceRow::Current);
        assert_eq!(term_of(q).terminal(), &Terminal::InstanceMember(InstanceMetadata::ObservedAt));
    }

    #[test]
    fn an_unrecorded_name_on_the_way_resolves_nothing() {
        assert_eq!(element_path("\"https://example.com/a\".\"https://example.com/z\"==3"), None);
    }

    #[test]
    fn a_sub_attribute_recheck_joins_one_unnest_per_level() {
        let path = element_path("\"https://example.com/a\".\"https://example.com/b\".\"https://example.com/c\"==3").expect("resolved");
        let statement = Query::select().cond_where(path.condition(Condition::all())).to_owned();
        assert_statement_snapshot!("element-path-a-sub-attribute-recheck-joins-one-unnest-per-level", statement);
    }

    #[test]
    fn a_history_path_is_held_by_the_history_row_and_walks_its_tree() {
        let path = element_path_in(
            "\"https://example.com/a\".\"https://uri.etsi.org/ngsi-ld/observedAt\">\"2024-01-01T00:00:00Z\"",
            ProbedRow::History,
        )
        .expect("resolved");
        assert_eq!(path.holder(), InstanceRow::History);
        let path = element_path_in("\"https://example.com/a\".\"https://example.com/b\"==3", ProbedRow::History).expect("resolved");
        let statement = Query::select().cond_where(path.condition(Condition::all())).to_owned();
        assert_statement_snapshot!("element-path-a-history-path-is-held-by-the-history-row-and-walks-its-tree", statement);
    }

    /// Clause 5.7.4.4 S2 checks `q` against the in-window instances, and
    /// clause 4.9 makes the last name of the path the target element: the
    /// sub-attribute is an element of each history row's tree.
    #[test]
    fn a_temporal_q_on_a_sub_attribute_walks_the_history_elements() {
        let statement = temporal("\"https://example.com/speed\".\"https://example.com/accuracy\">0.5");
        assert_statement_snapshot!("element-path-a-temporal-q-on-a-sub-attribute-walks-the-history-elements", statement);
    }

    #[test]
    fn a_temporal_q_on_a_nested_sub_attribute_unnests_each_level() {
        let statement = temporal("\"https://example.com/speed\".\"https://example.com/accuracy\".\"https://example.com/method\"==\"gps\"");
        assert_statement_snapshot!("element-path-a-temporal-q-on-a-nested-sub-attribute-unnests-each-level", statement);
    }

    #[test]
    fn a_temporal_q_on_a_sub_attribute_observed_at_reads_the_element_field() {
        let statement =
            temporal("\"https://example.com/speed\".\"https://example.com/accuracy\".\"https://uri.etsi.org/ngsi-ld/observedAt\">2026-01-01T00:00:00Z");
        assert_statement_snapshot!("element-path-a-temporal-q-on-a-sub-attribute-observed-at-reads-the-element-field", statement);
    }
}
