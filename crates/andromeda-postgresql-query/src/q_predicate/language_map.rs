//! The strings of a `LanguageProperty`'s `languageMap`, read as the clause 4.9
//! target values a Query Term compares.
//!
//! Clause 4.9 gives a `LanguageProperty` two target values. With no target
//! language it is "a value from any of the key-value pairs held within the
//! languageMap"; with one, "the Value associated to the matching key-value pair
//! … where the key matches the target language", and a language holding several
//! strings matches "as a single element from the array of values". Either way
//! the target value is one String of the map, so every operator (ordering,
//! pattern and range included) is decided string by string: some string has to
//! satisfy `==`, `>`, `~=` or a range, and `!=`, `!~=` and an excluded range
//! hold when the map exists and no string under the selection satisfies the
//! positive form ("No matching value is found").
//!
//! The expanded map is an array of `{"@language": …, "@value": …}` entries
//! (`@language` absent on the `@none` entry), held in the `value_object` of a
//! current or history row and of an element. Each entry is one string, so the
//! map is unnested and every comparison runs against one entry's `@value`
//! text.

use crate::q_predicate::{
    extended_filter_pattern::{CaseFolding, extended_filter_pattern},
    instance_row::InstanceRow,
    value_column::ValueColumn,
};
use andromeda_ngsi_ld_query::filter::{language_matching::LanguageMatching, target_language::LanguageSelector};
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_seaquery::{
    aggregate::count_all,
    cast::cast,
    collation::{PostgresCollation, collate},
    jsonb::{jsonb_agg, jsonb_array_elements},
    literal::{int_literal, text_literal},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
    spliced_case::spliced_case,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, value_placement::ValueField};
use sea_query::{Alias, CaseStatement, Expr as SeaExpr, ExprTrait, Func, Query, SelectStatement, SimpleExpr};

/// The alias one unnested `languageMap` entry is read under.
const ENTRY: &str = "ls";

/// The output column of `jsonb_array_elements`.
const ENTRY_VALUE: &str = "value";

/// Which strings of a `languageMap` a Query Term reads (clause 4.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageSelection<'a> {
    /// No target language: every string of the map, the `@none` one included.
    AnyLanguage,
    /// A target language, selecting the entries whose `@language` it admits
    /// under the matching mode: a tag compared case-insensitively (RFC 5646
    /// section 2.1.1), or RFC 4647 section 3.3.2 extended filtering.
    TargetLanguage(LanguageSelector<'a>, LanguageMatching),
}

/// The expanded `languageMap` of an attribute: a JSONB array of entries, or SQL
/// `NULL` (no entries at all) where the attribute is not a `LanguageProperty`.
#[derive(Debug, Clone)]
pub struct LanguageMap(SimpleExpr);

impl LanguageMap {
    /// The map an instance holds: its `value_object` when it was written as a
    /// `LanguageProperty`.
    ///
    /// The family is tested inside a `CASE` rather than beside the probe: the
    /// conjuncts of a `WHERE` are evaluated in whatever order the planner
    /// picks, and unnesting the object a structured Property holds in the same
    /// column would raise an error rather than yield no rows.
    #[must_use]
    pub fn of_instance(row: InstanceRow) -> LanguageMap {
        let language_property = int_literal(i64::from(AttributeKind::LanguageProperty.code()));
        let map = CaseStatement::new().case(row.attribute_family().eq(language_property), row.value(ValueColumn::Field(ValueField::Object)));
        LanguageMap(spliced_case(map))
    }

    /// A map held by an arbitrary expression, for tests that need no scan.
    #[cfg(test)]
    pub(crate) const fn of_column(map: SimpleExpr) -> LanguageMap {
        LanguageMap(map)
    }

    /// Whether the map holds a string under `selection`, which is what clause
    /// 4.9 makes a language-selected target element exist.
    #[must_use]
    pub fn holds(&self, selection: LanguageSelection<'_>) -> SimpleExpr {
        SeaExpr::exists(self.entries(selection, None))
    }

    /// Whether some string under `selection` passes `test`, which reads the
    /// string's text.
    #[must_use]
    pub fn some_string(&self, selection: LanguageSelection<'_>, test: impl FnOnce(SimpleExpr) -> SimpleExpr) -> SimpleExpr {
        SeaExpr::exists(self.entries(selection, Some(test(entry_text(keyword::VALUE)))))
    }

    /// The strings of the map under `selection` as JSON: the one there is, the
    /// array of several, and SQL `NULL` for none.
    ///
    /// Clause 4.9 makes "the Value associated to the matching key-value pair"
    /// the target value, and a language holding several strings is an array of
    /// them.
    #[must_use]
    pub fn value(&self, selection: LanguageSelection<'_>) -> SimpleExpr {
        let strings = || jsonb_agg(SeaExpr::col((Alias::new(ENTRY), Alias::new(ENTRY_VALUE))).json_get(text_literal(keyword::VALUE)));
        let mut scan = self.entries(selection, None);
        scan.clear_selects().expr(
            CaseStatement::new()
                .case(count_all().eq(int_literal(1)), strings().json_get(int_literal(0)))
                .finally(strings()),
        );
        scalar_subquery(scan)
    }

    /// The entries under `selection`, narrowed by `test` when there is one.
    fn entries(&self, selection: LanguageSelection<'_>, test: Option<SimpleExpr>) -> SelectStatement {
        let mut scan = Query::select();
        scan.expr(int_literal(1)).from_function(jsonb_array_elements(self.0.clone()), Alias::new(ENTRY));
        if let LanguageSelection::TargetLanguage(language, matching) = selection {
            scan.and_where(selects_entry(language, matching));
        }
        if let Some(test) = test {
            scan.and_where(test);
        }
        scan
    }
}

/// Whether the current entry's `@language` is a key `language` selects under
/// `matching`, the same decision
/// [`LanguageSelector::admits`] makes in memory.
///
/// The target language is the client's own text, so it reaches the statement
/// as a parameter: the tag itself, or the pattern restating the range.
///
/// The stored tag is collated under the byte-wise `C` collation, and so is the
/// parameter of the equality: RFC 5646 section 2.1.1 folds tags ASCII-only
/// and RFC 4647 section 3.3.2 compares subtags the same way, while under a
/// database whose default locale folds case Turkish-style the `lower()` of
/// `lower(tag) = lower(target)` and the case fold of `~*` would map `it-IT`
/// to `it-ıt` and lose it against `it-it`.
fn selects_entry(language: LanguageSelector<'_>, matching: LanguageMatching) -> SimpleExpr {
    let byte_order = PostgresCollation::byte_order();
    let tag = collate(entry_text(keyword::LANGUAGE), &byte_order);
    match (language, matching) {
        (LanguageSelector::Tag(wanted), LanguageMatching::TagEquality) => {
            let wanted = collate(cast(SeaExpr::val(wanted.as_str()), PostgresType::Text), &byte_order);
            Func::lower(tag).eq(Func::lower(wanted))
        }
        (LanguageSelector::Tag(_) | LanguageSelector::Range(_), LanguageMatching::ExtendedFiltering)
        | (LanguageSelector::Range(_), LanguageMatching::TagEquality) => tag.posix_matches_ignoring_case(cast(
            SeaExpr::val(extended_filter_pattern(language, CaseFolding::InTheOperator)),
            PostgresType::Text,
        )),
    }
}

/// One member of the current entry, as text: `"ls"."value" ->> '<keyword>'`.
fn entry_text(keyword: &str) -> SimpleExpr {
    SeaExpr::col((Alias::new(ENTRY), Alias::new(ENTRY_VALUE))).json_get_text(text_literal(keyword))
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::{
        instance_row::InstanceRow,
        language_map::{LanguageMap, LanguageSelection},
    };
    use andromeda_ngsi_ld_query::filter::{language_matching::LanguageMatching, target_language::TargetLanguage};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, literal::text_literal};
    use sea_query::{Alias, Expr as SeaExpr, ExprTrait, Query, SelectStatement, SimpleExpr};

    fn render(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    fn column_map() -> LanguageMap {
        LanguageMap::of_column(SeaExpr::col(Alias::new("map")))
    }

    fn language(text: &str) -> TargetLanguage {
        text.parse::<TargetLanguage>().expect("a valid target language")
    }

    fn equals_door(text: SimpleExpr) -> SimpleExpr {
        text.eq(text_literal("Door"))
    }

    /// Only a row written as a `LanguageProperty` offers its `value_object` as
    /// a map; any other family's object is never unnested.
    #[test]
    fn an_instance_row_offers_its_object_only_as_a_language_property() {
        let statement = render(LanguageMap::of_instance(InstanceRow::Current).holds(LanguageSelection::AnyLanguage));
        assert_statement_snapshot!("language-map-an-instance-row-offers-its-object-only-as-a-language-property", statement);
    }

    /// Clause 4.9: with a target language the target value is the string of
    /// that language's key-value pair, the tag compared case-insensitively
    /// (RFC 5646 section 2.1.1). Both sides of the equality fold under the
    /// `C` collation, so the fold is ASCII-only whatever locale the database
    /// defaults to.
    #[test]
    fn tag_equality_pins_the_language_of_the_string_it_reads_ignoring_case() {
        let tag = language("en-GB");
        let statement = render(column_map().some_string(LanguageSelection::TargetLanguage(tag.selector(), LanguageMatching::TagEquality), equals_door));
        assert_statement_snapshot!("language-map-tag-equality-pins-the-language-of-the-string-it-reads-ignoring-case", statement);
    }

    /// RFC 4647 section 3.3.2: under extended filtering the entry's tag is
    /// matched against the range's pattern, bound as a parameter. The `~*`
    /// case fold reads the collation of the stored tag, so that collation is
    /// `C` and the fold stays ASCII-only whatever locale the database
    /// defaults to.
    #[test]
    fn extended_filtering_matches_the_tag_against_the_range_pattern() {
        for (index, (text, matching)) in [
            ("en", LanguageMatching::ExtendedFiltering),
            ("de-*-DE", LanguageMatching::ExtendedFiltering),
            ("de-*-DE", LanguageMatching::TagEquality),
        ]
        .into_iter()
        .enumerate()
        {
            let target = language(text);
            assert_statement_snapshot!(
                format!("language-map-extended-filtering-matches-the-tag-against-the-range-pattern-{}", index + 1),
                render(column_map().holds(LanguageSelection::TargetLanguage(target.selector(), matching)))
            );
        }
    }

    /// The two comparisons a target language runs both fold the case of the
    /// stored tag, and both pin the fold to the `C` collation: a database
    /// whose default locale folds `I` Turkish-style must not turn `it-IT`
    /// into `it-ıt` before the comparison.
    #[test]
    fn both_comparisons_collate_the_stored_tag_under_the_byte_order() {
        let target = language("it-IT");
        let equality = render(column_map().holds(LanguageSelection::TargetLanguage(target.selector(), LanguageMatching::TagEquality)));
        let filtering = render(column_map().holds(LanguageSelection::TargetLanguage(target.selector(), LanguageMatching::ExtendedFiltering)));
        assert_statement_snapshot!("language-map-both-comparisons-collate-the-stored-tag-under-the-byte-order-1", equality);
        assert_statement_snapshot!("language-map-both-comparisons-collate-the-stored-tag-under-the-byte-order-2", filtering);
    }

    /// A language holding one string is that String, one holding several the
    /// array of them.
    #[test]
    fn the_value_under_a_language_is_its_string_or_the_array_of_its_strings() {
        let target = language("en");
        let statement = render(column_map().value(LanguageSelection::TargetLanguage(target.selector(), LanguageMatching::TagEquality)));
        assert_statement_snapshot!("language-map-the-value-under-a-language-is-its-string-or-the-array-of-its-strings", statement);
    }

    /// With no target language every entry is a candidate, the `@none` one
    /// included, so no tag is tested.
    #[test]
    fn no_target_language_reads_every_string() {
        let statement = render(column_map().some_string(LanguageSelection::AnyLanguage, equals_door));
        assert_statement_snapshot!("language-map-no-target-language-reads-every-string", statement);
    }

    #[test]
    fn the_map_of_every_instance_row_is_spliced() {
        for row in InstanceRow::one_of_each() {
            let LanguageMap(map) = LanguageMap::of_instance(row);
            assert!(matches!(map, SimpleExpr::Keyword(_)), "{row:?}: {map:?}");
        }
    }
}
