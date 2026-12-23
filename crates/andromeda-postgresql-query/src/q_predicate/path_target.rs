//! The target a path ends on in one history row, read out instead of tested
//! (clause 4.9).
//!
//! The target is answered as a row of its own that holds it in the value
//! columns of `attribute_history`, as an instance with that value would: an
//! instant in `value_date_time`, a vocabulary term by its IRI under the family
//! of a `VocabProperty`, and what a compound value or a `languageMap` holds as
//! the JSON a `JsonProperty` holds. What reads the value of a history row
//! therefore reads a target alike. An instance holding nothing at the path
//! answers no row.
//!
//! Of a sub-attribute held in several datasets the first one written is read,
//! as an ordering reads it.

use crate::q_predicate::{
    history_aliases::HistoryAliases,
    instance_row::{InstanceRow, ProbedRow},
    language_map::{LanguageMap, LanguageSelection},
    resolved_filter::ResolvedTerm,
    sub_attribute::{
        element_path::ElementPath,
        member_field::{StoredMember, single_type_name, unit_code_text},
    },
    value_object_member::member_value,
};
use andromeda_ngsi_ld_query::filter::{
    instance_metadata::InstanceMetadata,
    language_matching::LanguageMatching,
    reading::terminal::Terminal,
    target_language::LanguageSelector,
};
use andromeda_postgresql_schema::{current::SubAttribute, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::{
    cast::typed_null,
    jsonb::to_jsonb,
    literal::int_literal,
    pg_array::cardinality,
    pg_type::PostgresType,
    structured_value::sub_attribute_value_object,
    unnest::composite_field,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, value_kind::ValueKind, value_placement::ValueField};
use sea_query::{Alias, CaseStatement, Expr as SeaExpr, ExprTrait, Func, Iden, Query, SelectStatement, SimpleExpr};
use strum::IntoEnumIterator;

/// Alias `reached`: the row the target was read from.
#[derive(Iden, Clone, Copy)]
#[iden = "reached"]
struct Reached;

/// Column `target`: the target in the form its instance holds it in.
#[derive(Iden, Clone, Copy)]
#[iden = "target"]
struct Target;

/// The target of a path that ends below the own value of a history row.
pub struct PathTarget {
    /// The target, read from the row under [`PathTarget::row_alias`].
    target: SimpleExpr,
    /// What it is held as, read from [`Reached`].
    held: HeldValue,
}

impl PathTarget {
    /// The alias of the history row a target is read from.
    #[must_use]
    pub fn row_alias() -> Alias {
        HistoryAliases::top_level().instance()
    }

    /// The target of `term` in a history row of its attribute; `None` where it
    /// is the own value of the row, which the row holds in its value columns.
    #[must_use]
    pub fn below_the_row(term: &ResolvedTerm<'_>) -> Option<PathTarget> {
        let element = ElementPath::of_resolved(term, ProbedRow::History);
        let holder = element.holder();
        let (target, held) = match term.term().terminal() {
            Terminal::OwnValue => {
                return Some(PathTarget {
                    target: element.first_element()?,
                    held: HeldValue::of_element(),
                });
            }
            Terminal::InstanceMember(member) => HeldValue::of_member(*member, holder),
            Terminal::Language { language, matching } => HeldValue::of_json(language_value(language.selector(), *matching, holder)),
            Terminal::Members(members) => HeldValue::of_json(member_value(members, holder)),
            Terminal::ByFamily { language, matching, members } => {
                let by_language = language_value(LanguageSelector::Tag(language.as_borrowed()), *matching, holder);
                HeldValue::of_json(Func::coalesce([by_language, member_value(members, holder)]).into())
            }
        };
        Some(PathTarget {
            target: element.read_of_first(target),
            held,
        })
    }

    /// The target in the row `row` reads, as a row holding it in the value
    /// columns. `row` reads one history row under [`PathTarget::row_alias`] and
    /// projects nothing.
    #[must_use]
    pub fn read_from(self, mut row: SelectStatement) -> SelectStatement {
        row.expr_as(self.target, Target);
        let mut read = Query::select();
        read.from_subquery(row, Reached);
        self.held.project(&mut read);
        read
    }
}

/// The target a [`PathTarget`] read.
fn reached() -> SimpleExpr {
    SeaExpr::col((Reached, Target))
}

/// The strings the `languageMap` of `holder` holds under `language`, as JSON.
fn language_value(language: LanguageSelector<'_>, matching: LanguageMatching, holder: InstanceRow) -> SimpleExpr {
    LanguageMap::of_instance(holder).value(LanguageSelection::TargetLanguage(language, matching))
}

/// A value in the columns a history row holds one in.
struct HeldValue {
    /// Whether there is one.
    presence: SimpleExpr,
    /// The code of the family an instance with the value is of.
    family: SimpleExpr,
    /// The code of the kind the value is of.
    kind: SimpleExpr,
    /// The fields that hold it, every other one being `NULL`.
    fields: Vec<(ValueField, SimpleExpr)>,
}

impl HeldValue {
    /// The own value of the element reached, which records its family whatever
    /// else it holds.
    fn of_element() -> HeldValue {
        let of = |field: SubAttribute| composite_field(reached(), &field);
        HeldValue {
            presence: of(SubAttribute::AttributeKind).is_not_null(),
            family: of(SubAttribute::AttributeKind),
            kind: of(SubAttribute::ValueKind),
            fields: ValueField::iter()
                .map(|field| {
                    let held = match field {
                        ValueField::Object => sub_attribute_value_object(SubAttribute::STRUCTURED_VALUE_FIELDS.map(of)),
                        ValueField::Number | ValueField::String | ValueField::Boolean | ValueField::Geometry | ValueField::DateTime | ValueField::Uri => {
                            of(field.in_element())
                        }
                    };
                    (field, held)
                })
                .collect(),
        }
    }

    /// A value of `kind`, of an instance of `family`, that `field` holds as
    /// `value`.
    fn in_field(family: AttributeKind, kind: ValueKind, field: ValueField, value: SimpleExpr) -> HeldValue {
        HeldValue {
            presence: reached().is_not_null(),
            family: int_literal(i64::from(family.code())),
            kind: int_literal(i64::from(kind.code())),
            fields: vec![(field, value)],
        }
    }

    /// The JSON `target` beside the value it is held as.
    fn of_json(target: SimpleExpr) -> (SimpleExpr, HeldValue) {
        let held = HeldValue::in_field(AttributeKind::JsonProperty, ValueKind::Object, ValueField::Object, reached());
        (target, held)
    }

    /// What `holder` holds `member` as beside the value it is held as. An
    /// `objectType` listing several types is an array of them.
    fn of_member(member: InstanceMetadata, holder: InstanceRow) -> (SimpleExpr, HeldValue) {
        let family = if member.holds_vocabulary_term() {
            AttributeKind::VocabProperty
        } else {
            AttributeKind::Property
        };
        match StoredMember::of(member, holder) {
            StoredMember::Instant(instant) => (instant, HeldValue::in_field(family, ValueKind::DateTime, ValueField::DateTime, reached())),
            StoredMember::UnitCode(code) => (
                code,
                HeldValue::in_field(family, ValueKind::String, ValueField::String, unit_code_text(reached())),
            ),
            StoredMember::Text(text) => (text, HeldValue::in_field(family, ValueKind::Uri, ValueField::Uri, reached())),
            StoredMember::TypeKeys(keys) => {
                let several = || cardinality(reached()).gt(int_literal(1));
                let kind = CaseStatement::new()
                    .case(several(), int_literal(i64::from(ValueKind::Object.code())))
                    .finally(int_literal(i64::from(ValueKind::Uri.code())));
                let held = HeldValue {
                    presence: reached().is_not_null(),
                    family: int_literal(i64::from(family.code())),
                    kind: kind.into(),
                    fields: vec![
                        (ValueField::Uri, single_type_name(&reached())),
                        (ValueField::Object, CaseStatement::new().case(several(), to_jsonb(reached())).into()),
                    ],
                };
                (keys, held)
            }
            StoredMember::Unheld => (
                typed_null(PostgresType::Text),
                HeldValue::in_field(family, ValueKind::String, ValueField::String, reached()),
            ),
        }
    }

    /// Have `read` answer the value under the value columns of history, and no
    /// row where there is none.
    fn project(self, read: &mut SelectStatement) {
        let mut fields = self.fields;
        read.expr_as(self.family, AttributeHistory::AttributeKind)
            .expr_as(self.kind, AttributeHistory::ValueKind)
            .and_where(self.presence);
        for field in ValueField::iter() {
            let held = fields
                .iter()
                .position(|(held, _)| *held == field)
                .map(|position| fields.swap_remove(position).1);
            read.expr_as(held.unwrap_or_else(|| typed_null(null_type(field))), field.in_history());
        }
    }
}

/// The type of a `NULL` standing in `field`. A geometry is read for its
/// presence and as text alone, which a `NULL` text answers alike.
const fn null_type(field: ValueField) -> PostgresType {
    match field {
        ValueField::Number => PostgresType::Numeric,
        ValueField::String | ValueField::Uri | ValueField::Geometry => PostgresType::Text,
        ValueField::Boolean => PostgresType::Boolean,
        ValueField::Object => PostgresType::Jsonb,
        ValueField::DateTime => PostgresType::Timestamptz,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        q_predicate::{lowered_filter::term_of, path_target::PathTarget, resolved_filter::ResolvedTerm},
        query_names::QueryNames,
    };
    use andromeda_ngsi_ld_query::{
        filter::{language_matching::LanguageMatching, reading::term_reading::TermReading, value_path::ValuePath},
        name_stage::Written,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use sea_query::{Alias, Query, SelectStatement};

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("speed", 7), ("address", 15), ("city", 16), ("district", 17)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            ..QueryNames::default()
        }
    }

    /// The statement reading the target of `term` in one history row; `None`
    /// where the row's own value is the target.
    fn target(term: &TermReading) -> Option<SelectStatement> {
        let row = Query::select().from_as(Alias::new("in_effect"), PathTarget::row_alias()).limit(1).to_owned();
        let resolved = ResolvedTerm::of(term, &names()).expect("recorded names");
        PathTarget::below_the_row(&resolved).map(|target| target.read_from(row))
    }

    fn target_of(path: &str) -> SelectStatement {
        target(&term_of(path)).expect("a target below the row")
    }

    #[test]
    fn the_own_value_of_the_row_is_no_target_below_it() {
        for path in ["\"https://example.com/speed\"", "\"https://example.com/speed\"[*]"] {
            assert!(target(&term_of(path)).is_none(), "{path}");
        }
    }

    /// Clause 4.9 gives a one-member group the language of a `languageMap` and
    /// the member of a compound value, and the family of the instance decides.
    #[test]
    fn a_group_reads_the_language_or_the_member_the_family_of_the_instance_gives_it() {
        assert_statement_snapshot!(
            "path-target-a-group-reads-the-language-or-the-member-the-family-of-the-instance-gives-it",
            target_of("\"https://example.com/address\"[city]")
        );
    }

    #[test]
    fn a_path_of_several_members_reads_no_language() {
        assert_statement_snapshot!(
            "path-target-a-path-of-several-members-reads-no-language",
            target_of("\"https://example.com/address\"[building.floor]")
        );
    }

    /// Under extended filtering a language may select several strings, which
    /// are read as the array of them.
    #[test]
    fn a_language_only_a_tag_or_a_range_spells_reads_the_strings_it_selects() {
        for (index, (path, matching)) in [
            ("\"https://example.com/address\"[en-GB]", LanguageMatching::TagEquality),
            ("\"https://example.com/address\"[de-*-DE]", LanguageMatching::ExtendedFiltering),
        ]
        .into_iter()
        .enumerate()
        {
            let path = path.parse::<ValuePath<Written>>().expect("a path").into_expanded().expect("absolute names");
            assert_statement_snapshot!(
                format!("path-target-a-language-only-a-tag-or-a-range-spells-reads-the-strings-it-selects-{}", index + 1),
                target(&TermReading::of_path(&path, matching)).expect("a target below the row")
            );
        }
    }

    /// The members of a geometry are read from its `GeoJSON` object.
    #[test]
    fn a_geometry_type_is_read_from_its_geojson_object() {
        assert_statement_snapshot!(
            "path-target-a-geometry-type-is-read-from-its-geojson-object",
            target_of("\"https://example.com/address\"[type]")
        );
    }

    #[test]
    fn a_sub_attribute_is_the_first_element_at_the_end_of_the_chain() {
        assert_statement_snapshot!(
            "path-target-a-sub-attribute-is-the-first-element-at-the-end-of-the-chain",
            target_of("\"https://example.com/address\".\"https://example.com/city\".\"https://example.com/district\"")
        );
    }

    #[test]
    fn a_group_after_a_sub_attribute_reads_the_value_of_the_element() {
        assert_statement_snapshot!(
            "path-target-a-group-after-a-sub-attribute-reads-the-value-of-the-element",
            target_of("\"https://example.com/address\".\"https://example.com/city\"[name.short]")
        );
    }

    /// Every member of an instance is held as the value it is: an instant, the
    /// text of a code, a URI, a vocabulary term, or an array of several.
    #[test]
    fn a_member_of_the_instance_is_held_as_the_value_it_is() {
        for member in [
            "observedAt",
            "createdAt",
            "modifiedAt",
            "expiresAt",
            "unitCode",
            "datasetId",
            "hasValueType",
            "hasObjectType",
        ] {
            let path = format!("\"https://example.com/speed\".\"https://uri.etsi.org/ngsi-ld/{member}\"");
            assert_statement_snapshot!(
                format!(
                    "path-target-a-member-of-the-instance-is-held-as-the-value-it-is-{}",
                    member.to_ascii_lowercase()
                ),
                target_of(&path)
            );
        }
    }

    #[test]
    fn a_member_of_a_sub_attribute_is_read_from_the_element() {
        assert_statement_snapshot!(
            "path-target-a-member-of-a-sub-attribute-is-read-from-the-element",
            target_of("\"https://example.com/address\".\"https://example.com/city\".\"https://uri.etsi.org/ngsi-ld/observedAt\"")
        );
    }
}
