//! The index path of an ordering (`>`, `>=`, `<`, `<=`) or a range (`==a..b`)
//! on an attribute's own value whose operand is a number, a `DateTime`, a
//! `Date` or a `Time`.
//!
//! Such a term compiles to its typed column and, where an operand may match a
//! `languageMap` string or a JSON literal, a language arm and a literal arm
//! ([`OwnValueArms`]) that no value index orders, so the candidates read each
//! arm on its own: the typed arm as a range scan of `idx_ca_value_number`, of
//! `idx_ca_value_date_time` or, for a `Date` and a `Time`, which are held as
//! fixed-width text under their value kinds, of `idx_ca_value_string`; any
//! language arm through the attribute's `LanguageProperty` rows; any literal
//! arm through the rows whose `value_object` contains the `@type` of a JSON
//! literal, which `idx_ca_value_object` answers. Each of the typed indexes
//! includes the Entity key and the instance's expiry, and the string index the
//! value kind, so the typed arm reads its keys index-only.
//!
//! No other operand is offered. A String orders under the ICU root collation
//! (clause 4.9 recommends the UCA), which the byte-ordered
//! `idx_ca_value_string` cannot range over, and the clause 4.9 grammar
//! compares no boolean or URI by order.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        equality_term::range_arms,
        instance_row::InstanceRow,
        keyed_branches::{BoundedCandidates, branch, entries_of, entry, language_property_rows, union_of},
        ordering_term::ordering_arms,
        own_value_arms::OwnValueArms,
    },
};
use andromeda_ngsi_ld_query::filter::reading::{operand::Operand, scalar_test::ScalarTest};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::Condition;

/// Whether a value index orders an operand the way the term compares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OperandOrder {
    /// The typed column's index orders the operand's kind as the term does.
    Indexed,
    /// No index orders the operand's kind as the term does.
    Unindexed,
}

/// The order a value index gives `operand`.
const fn operand_order(operand: &Operand) -> OperandOrder {
    match operand {
        Operand::Number(_) | Operand::DateTime(_) | Operand::Date(_) | Operand::Time(_) => OperandOrder::Indexed,
        Operand::Boolean(_) | Operand::Text(_) | Operand::Uri(_) => OperandOrder::Unindexed,
    }
}

/// The order a value index gives the operand bounding `test`: the operand of
/// an ordering, or the lower bound of a range, whose bounds are of one kind,
/// so it says how both are ordered. A test that is neither is ordered by no
/// index.
///
/// A range outside its bounds (`!=a..b`) is a complement, which never
/// narrows: an Entity holds when its value lies outside, which an index of
/// values inside cannot enumerate. Its polarity is read beside its test.
pub(crate) const fn index_order(test: &ScalarTest) -> OperandOrder {
    match test {
        ScalarTest::Ordered { operand, .. } => operand_order(operand),
        ScalarTest::Within(interval) => operand_order(interval.min()),
        ScalarTest::EqualsAny(_) | ScalarTest::Matches(_) | ScalarTest::Unsatisfiable => OperandOrder::Unindexed,
    }
}

/// `SELECT "entity_key"` over the rows of `attribute` whose own value passes
/// `test`, asserted, and the index entries that bound them, for a `test` a
/// value index orders ([`index_order`]); `None` for a test that is neither an
/// ordering nor a range.
pub(crate) fn ordering_candidates(attribute: AttributeNameKey, test: &ScalarTest, rows: &EntityRowRefs) -> Option<BoundedCandidates> {
    let row = InstanceRow::Current;
    let arms = match test {
        ScalarTest::Ordered { relation, operand } => ordering_arms(*relation, operand, row),
        ScalarTest::Within(interval) => range_arms(interval, row),
        ScalarTest::EqualsAny(_) | ScalarTest::Matches(_) | ScalarTest::Unsatisfiable => return None,
    };
    let OwnValueArms {
        typed,
        keys,
        language,
        literal,
    } = arms;
    let language_rows = |language| (Some(language_property_rows()), Condition::all().add(language));
    let language_entry = language.clone().map(language_rows).map(|(held, test)| entry(rows, attribute, held, test));
    let literal_entry = literal.clone().map(|test| entry(rows, attribute, None, test));
    let entries = keys
        .into_iter()
        .map(|key| entry(rows, attribute, None, Condition::all().add(key)))
        .chain(language_entry)
        .chain(literal_entry);
    let language = language.map(language_rows).map(|(held, test)| branch(rows, attribute, held, test));
    let literal = literal.map(|test| branch(rows, attribute, None, test));
    Some(BoundedCandidates {
        candidates: union_of([branch(rows, attribute, None, typed)].into_iter().chain(language).chain(literal))?,
        entries: entries_of(entries)?,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        one_time_gate::CandidateBound,
        q_predicate::{keyed_term::keyed_candidates, lowered_filter::reading_of},
        query_names::QueryNames,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::SelectStatement;

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("observedOn", 21), ("source", 7), ("reading", 30)]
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

    /// A `languageMap` holds no time value, so the one branch ranges over the
    /// date-time index.
    #[test]
    fn a_date_time_ordering_reads_the_date_time_index_alone() {
        let statement = candidates("\"https://example.com/observedOn\">2024-01-15T12:00:00Z").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-date-time-ordering-reads-the-date-time-index-alone", statement);
    }

    /// A `Date` is held as its fixed-width text under value kind 8, whose
    /// byte order is chronological, so its branch ranges over the string index.
    #[test]
    fn a_date_ordering_reads_the_string_index_by_its_text() {
        let statement = candidates("\"https://example.com/observedOn\"<=2024-01-15").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-date-ordering-reads-the-string-index-by-its-text", statement);
    }

    /// A `Time` is held in its fixed-width storage encoding under value kind 9.
    #[test]
    fn a_time_ordering_reads_the_string_index_by_its_fixed_width_encoding() {
        let statement = candidates("\"https://example.com/observedOn\">12:00:00Z").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-time-ordering-reads-the-string-index-by-its-fixed-width-encoding", statement);
    }

    #[test]
    fn a_date_time_range_reads_both_bounds_from_the_date_time_index() {
        let statement = candidates("\"https://example.com/observedOn\"==2024-01-01T00:00:00Z..2024-02-01T00:00:00Z").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-date-time-range-reads-both-bounds-from-the-date-time-index", statement);
    }

    /// Clause 4.22: a past-due instance holds no value, so no branch offers it.
    #[test]
    fn every_branch_skips_an_expired_instance() {
        let statement = candidates("\"https://example.com/observedOn\">2024-01-15T12:00:00Z").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-every-branch-skips-an-expired-instance", statement);
    }

    /// `NaN` is unordered, so the range leaves it out of `>` as the term does.
    #[test]
    fn a_number_ordering_reads_the_number_index() {
        let statement = candidates("\"https://example.com/reading\">990").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-number-ordering-reads-the-number-index", statement);
    }

    #[test]
    fn a_number_range_reads_both_bounds_from_the_number_index() {
        let statement = candidates("\"https://example.com/reading\"==1..5").expect("keyed");
        assert_statement_snapshot!("keyed-ordering-a-number-range-reads-both-bounds-from-the-number-index", statement);
    }

    /// A String orders under the ICU root collation, which no index orders,
    /// and a range with bounds of two kinds holds nothing.
    #[test]
    fn a_string_ordering_or_a_mixed_range_is_not_keyed() {
        for q in [
            "\"https://example.com/reading\">\"23:58:00\"",
            "\"https://example.com/reading\"==2024-01-01..\"z\"",
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }

    #[test]
    fn an_excluded_range_or_a_value_list_is_not_keyed() {
        for q in [
            "\"https://example.com/observedOn\"!=2024-01-01..2024-02-01",
            "\"https://example.com/observedOn\"==2024-01-01,2024-02-01",
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }

    #[test]
    fn an_ordering_on_a_sub_attribute_a_member_or_an_unrecorded_attribute_is_not_keyed() {
        for q in [
            "\"https://example.com/observedOn\".\"https://example.com/source\">2024-01-15",
            "\"https://example.com/observedOn\"[at]>2024-01-15",
            "\"https://example.com/unrecorded\">2024-01-15",
        ] {
            assert_eq!(candidates(q), None, "{q}");
        }
    }
}
