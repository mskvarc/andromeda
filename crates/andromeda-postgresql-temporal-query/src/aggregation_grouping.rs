//! Group-key projection for the `aggrGroupBy` temporal aggregation grouping
//! extension.
//!
//! Clause 4.5.19 fixes the aggregation key at `(attribute, datasetId, period)`.
//! The extension partitions each of those groups further, by one or more
//! grouping terms. Every term adds a column to the statement's `GROUP BY` and
//! `ORDER BY`, ahead of the period so a group's periods stay contiguous:
//!
//! - `datasetId` is already a key column (clause 4.5.5), so it splits nothing
//!   new and the reader reads the value from the row it already decodes.
//! - `unitCode` and the attribute family (`type`) become key columns, which is
//!   what turns clause 4.5.2's mixed-unit refusal into one group per unit; the
//!   [`crate::aggregation_group`] guard is told the facet is promoted so it no
//!   longer treats the (now-uniform) span as a contradiction.
//! - `id` is the same for every row of an entity's representation, so it adds no
//!   key column and the reader supplies the value.
//! - `scope` keys on the Scope in force at the row's instant
//!   ([`crate::scope_in_force`]), in the two columns of a value-in-effect key.
//! - A calendar or cyclic bucket keys on the instant the row carries on the
//!   Temporal Property the term names, truncated or folded. That property may
//!   be another than the axis of the query, and a row carrying none is keyed
//!   `NULL`, the absent key.
//! - A value-in-effect key correlates the attribute's value at each instant
//!   through a `JOIN LATERAL` selecting the instance whose axis value is the
//!   greatest not after the aggregated row's (the "in effect at t" rule). It
//!   keys on the text its group is answered under ([`crate::group_key_text`]),
//!   `@none` where no value is in effect, so the values of one key are
//!   aggregated together and no key is answered twice. Beside the text it keys
//!   on what that is answered as ([`crate::group_key_form`]), so the reader
//!   refuses a value no one text stands for and compacts a vocabulary term. A
//!   term the grouping names is keyed by its name ([`crate::group_key_term`]).
//!   The instance in effect is chosen first and the path of the key applied to
//!   it second ([`PathTarget`]): one holding nothing at the path is keyed
//!   `@none`, whatever an older one holds there.

use crate::{
    aggregation_group::PromotedGroupFacets,
    alias::Ah,
    group_key_form::GroupKeyForm,
    group_key_term::ValueKeyColumns,
    group_key_text::or_absent_key,
    scope_in_force::join_scope_in_force,
};
use andromeda_ngsi_ld_query::temporal::grouping::{
    bucket_term::{BucketKind, BucketTerm},
    compiled_grouping::{CompiledGroupKey, CompiledGrouping},
    entity_member::EntityMember,
    term_names::TermNames,
    time_bucket::TimeBucket,
};
use andromeda_postgresql_query::{
    history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, axis::axis_column},
    q_predicate::{path_target::PathTarget, resolved_filter::ResolvedTerm},
    query_names::QueryNames,
};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    date_field::{date_part, date_trunc},
    literal::false_literal,
};
use andromeda_postgresql_stored_form::{history_grain::HistoryGrain, tombstone::carries_a_value};
use sea_query::{Alias, Expr, ExprTrait, Func, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// Which facets an `aggrGroupBy` promotes to group keys, for the mixed-group
/// guard, computed from the grouping alone so the SQL builder and the reader
/// agree without one depending on the other.
#[must_use]
pub fn promoted_facets(grouping: &CompiledGrouping) -> PromotedGroupFacets {
    let mut promoted = PromotedGroupFacets::default();
    for key in grouping.keys() {
        match key {
            CompiledGroupKey::Member(EntityMember::UnitCode) => promoted.units = true,
            CompiledGroupKey::Member(EntityMember::Type) => promoted.families = true,
            CompiledGroupKey::Member(EntityMember::DatasetId | EntityMember::Id | EntityMember::Scope)
            | CompiledGroupKey::Bucket(_)
            | CompiledGroupKey::Value(_) => {}
        }
    }
    promoted
}

/// The projected column name grouping term `index` is read back under.
#[must_use]
pub fn group_key_column(index: usize) -> String {
    format!("group_key_{index}")
}

/// The projected column name the form of the value key of grouping term `index`
/// is read back under.
#[must_use]
pub fn group_key_form_column(index: usize) -> String {
    format!("group_key_form_{index}")
}

/// The projected alias for grouping term `index`.
fn group_key_alias(index: usize) -> Alias {
    Alias::new(group_key_column(index))
}

/// The projected alias for the form of the value key of grouping term `index`.
fn group_key_form_alias(index: usize) -> Alias {
    Alias::new(group_key_form_column(index))
}

/// The alias the value or the Scope in effect term `index` keys on is joined
/// under.
fn value_key_alias(index: usize) -> Alias {
    Alias::new(format!("gk{index}"))
}

/// The attribute-history alias inside term `index`'s value-in-effect lateral.
fn value_key_history_alias(index: usize) -> Alias {
    Alias::new(format!("ahk{index}"))
}

/// The Postgres `date_trunc`/`date_part` field a calendar or cyclic bucket names.
const fn bucket_field(bucket: BucketTerm) -> &'static str {
    match bucket {
        BucketTerm::Year => "year",
        BucketTerm::Month | BucketTerm::MonthOfYear => "month",
        BucketTerm::Week => "week",
        BucketTerm::Day => "day",
        BucketTerm::Hour | BucketTerm::HourOfDay => "hour",
        BucketTerm::DayOfWeek => "dow",
    }
}

/// Project each `aggrGroupBy` term and return the keys it groups by, in term
/// order.
///
/// The caller groups and orders by the keys between the fixed key and the
/// period, so a group's periods stay contiguous. A term that adds no key
/// column (`datasetId`, `id`) returns none.
///
/// A grouping by the Scope reads the CTE [`crate::scope_in_force`] names, which
/// the statement around the aggregation states.
pub fn apply_grouping(
    select: &mut SelectStatement,
    grouping: &CompiledGrouping,
    axis: AttributeHistory,
    branch: &HistoryBranch,
    of: &HistoryOf,
    names: &QueryNames,
) -> Vec<SimpleExpr> {
    let mut keys = Vec::with_capacity(grouping.keys().len());
    for (index, key) in grouping.keys().iter().enumerate() {
        match key {
            CompiledGroupKey::Member(EntityMember::DatasetId | EntityMember::Id) => {
                // datasetId already keys the group, and id is one for the
                // entity. Neither adds a key column; the reader supplies the value.
            }
            CompiledGroupKey::Member(EntityMember::Scope) => {
                let key = join_scope_in_force(select, value_key_alias(index), axis);
                keys.extend(project_key_in_effect(select, index, key));
            }
            CompiledGroupKey::Member(EntityMember::UnitCode) => keys.push(Expr::col((Ah, AttributeHistory::UnitCodeId))),
            CompiledGroupKey::Member(EntityMember::Type) => keys.push(Expr::col((Ah, AttributeHistory::AttributeKind))),
            CompiledGroupKey::Bucket(TimeBucket { timeproperty, term }) => {
                let instant = Expr::col((Ah, axis_column(*timeproperty)));
                let expr = match term.kind() {
                    BucketKind::Calendar => date_trunc(bucket_field(*term), instant),
                    BucketKind::Cyclic => date_part(bucket_field(*term), instant),
                };
                select.expr_as(expr.clone(), group_key_alias(index));
                keys.push(expr);
            }
            CompiledGroupKey::Value(key) => {
                let in_effect = InEffect {
                    path: ResolvedTerm::of(&key.reading, names),
                    axis,
                    term_names: grouping.term_names(),
                };
                let key = join_value_in_effect(select, index, &in_effect, branch, of);
                keys.extend(project_key_in_effect(select, index, key));
            }
        }
    }
    keys
}

/// Project the text and the form of `key`, which is SQL `NULL` at an instant
/// nothing is in effect at, as term `index`, and answer the two columns to group
/// by.
fn project_key_in_effect(select: &mut SelectStatement, index: usize, key: ValueKeyColumns) -> [SimpleExpr; 2] {
    let text = or_absent_key(key.text);
    let form: SimpleExpr = Func::coalesce([key.form, GroupKeyForm::Text.literal()]).into();
    select
        .expr_as(text.clone(), group_key_alias(index))
        .expr_as(form.clone(), group_key_form_alias(index));
    [text, form]
}

/// What one value key reads at each aggregated instant.
struct InEffect<'k> {
    /// The path of the key with its names resolved, `None` when one of them was
    /// never recorded.
    path: Option<ResolvedTerm<'k>>,
    /// The Temporal Property an instance is in effect on.
    axis: AttributeHistory,
    /// The vocabulary terms keyed by their name.
    term_names: &'k TermNames,
}

/// Join the value in effect at each aggregated instant for one value key, and
/// answer the key it gives the row.
///
/// Reads the history of the aggregated entity, which `of` names: the instance
/// of the key attribute whose axis value is the greatest one not after the
/// aggregated row's axis value (clause 4.8; the "in effect at t" rule). A
/// tombstone carries no value, so it is excluded.
/// The key and its form are SQL `NULL` at an instant that finds no instance, and
/// where the instance holds nothing at the path.
fn join_value_in_effect(
    select: &mut SelectStatement,
    index: usize,
    InEffect { path, axis, term_names }: &InEffect<'_>,
    branch: &HistoryBranch,
    of: &HistoryOf,
) -> ValueKeyColumns {
    let (path, axis) = (path.as_ref(), *axis);
    let history = value_key_history_alias(index);
    let target = path.and_then(PathTarget::below_the_row);
    let row = if target.is_some() { PathTarget::row_alias() } else { history.clone() };
    // A name the dictionary never keyed was never written, so nothing is in
    // effect at the path anywhere.
    let of_attribute = path.map_or_else(false_literal, |path| {
        Expr::col((row.clone(), HistoryGrain::AttributeNameKey)).eq(path.attribute().get())
    });
    let mut in_effect = Query::select();
    in_effect
        .from(attribute_rows(branch, of, row.clone()))
        .and_where(of_attribute)
        .and_where(carries_a_value(row.clone()))
        .and_where(Expr::col((row.clone(), axis)).lte(Expr::col((Ah, axis))))
        .order_by((row, axis), Order::Desc)
        .limit(1);
    let mut lateral = match target {
        Some(target) => Query::select().from_subquery(target.read_from(in_effect), history.clone()).to_owned(),
        None => in_effect,
    };
    let key = ValueKeyColumns::of(history, term_names);
    lateral.expr_as(key.text, group_key_alias(index)).expr_as(key.form, group_key_form_alias(index));
    select.join_lateral(JoinType::LeftJoin, lateral.take(), value_key_alias(index), SimpleExpr::from(true));
    ValueKeyColumns {
        text: Expr::col((value_key_alias(index), group_key_alias(index))),
        form: Expr::col((value_key_alias(index), group_key_form_alias(index))),
    }
}

#[cfg(test)]
mod tests {
    use crate::{aggregation_grouping::apply_grouping, alias::Ah};
    use andromeda_ngsi_ld_query::{
        filter::{language_matching::LanguageMatching, value_path::ValuePath},
        name_stage::Written,
        temporal::grouping::compiled_grouping::{CompiledGroupKey, CompiledGrouping, ValueKey},
    };
    use andromeda_postgresql_query::{
        history_source::{HistoryBranch, HistoryOf},
        query_names::QueryNames,
    };
    use andromeda_postgresql_schema::temporal::AttributeHistory;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use sea_query::{Alias, Expr, Query, SelectStatement};

    /// Rows grouped by the values at `paths` of the history of one Entity, over
    /// a dictionary holding `address`, `city` and `speed`.
    fn grouped_by(paths: &[&str]) -> SelectStatement {
        let keys = paths.iter().map(|path| {
            let written: ValuePath<Written> = path.parse().expect("a value path");
            let expanded = written.clone().into_expanded().expect("absolute names");
            CompiledGroupKey::Value(Box::new(ValueKey::new(written, &expanded, LanguageMatching::TagEquality).expect("a key")))
        });
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("address", 15), ("city", 16), ("speed", 7)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            ..QueryNames::default()
        };
        let mut select = Query::select();
        select.from_as(Alias::new("rows"), Ah);
        let group_by = apply_grouping(
            &mut select,
            &CompiledGrouping::new(keys.collect()),
            AttributeHistory::ObservedAt,
            &HistoryBranch::live_recorded(),
            &HistoryOf::Entity(Expr::val("urn:ngsi-ld:Van:1")),
            &names,
        );
        select.add_group_by(group_by);
        select
    }

    #[test]
    fn a_bare_attribute_is_keyed_by_the_instance_in_effect_itself() {
        assert_statement_snapshot!(
            "aggregation-grouping-a-bare-attribute-is-keyed-by-the-instance-in-effect-itself",
            grouped_by(&["\"https://example.com/address\""])
        );
    }

    /// The limit stays on the instance in effect, below the path: an older
    /// instance holding the member keys nothing.
    #[test]
    fn a_path_is_applied_to_the_one_instance_in_effect() {
        assert_statement_snapshot!(
            "aggregation-grouping-a-path-is-applied-to-the-one-instance-in-effect",
            grouped_by(&["\"https://example.com/speed\".\"https://uri.etsi.org/ngsi-ld/observedAt\""])
        );
    }

    /// Two paths of one attribute are two levels, each read and projected under
    /// names of its own.
    #[test]
    fn two_paths_of_one_attribute_are_two_keys() {
        assert_statement_snapshot!(
            "aggregation-grouping-two-paths-of-one-attribute-are-two-keys",
            grouped_by(&[
                "\"https://example.com/address\"[city]",
                "\"https://example.com/address\".\"https://example.com/city\""
            ])
        );
    }

    /// A sub-attribute no write ever named is in effect nowhere, whatever its
    /// attribute holds.
    #[test]
    fn a_path_naming_an_unrecorded_sub_attribute_finds_no_instance() {
        assert_statement_snapshot!(
            "aggregation-grouping-a-path-naming-an-unrecorded-sub-attribute-finds-no-instance",
            grouped_by(&["\"https://example.com/address\".\"https://example.com/never\""])
        );
    }
}
