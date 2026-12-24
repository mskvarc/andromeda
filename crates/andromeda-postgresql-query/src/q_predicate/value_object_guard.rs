//! The Attributes whose own values a count reads without their readings of
//! `value_object`, and the guard that tells whether it may.
//!
//! Beside the typed column holding the operand's kind, `q` reads an own value
//! in `value_object`: the structured value an equality includes the operand
//! in, the strings of a `languageMap` an ordering, a range or a pattern tests
//! one by one, and the JSON a Property's JSON literal holds. In a walk these
//! readings join the typed index test in an `OR`, so PostgreSQL cannot count
//! from the typed index alone.
//!
//! Each of these readings reads `value_object` alone, and a current instance
//! sets `value_object` exactly where its value kind is Object, as the one value
//! column its row sets. Where no current instance of an Attribute holds an
//! Object value, every such reading of the Attribute's current rows is NULL or
//! FALSE, never TRUE. A term's assertion is read by `WHERE` and its complement
//! counts an unknown as a failure, so leaving such a reading out of its
//! disjunction, or out of the String targets of `!~=`, changes no result under
//! either polarity. A literal reading implies that the instance is a Property
//! holding a JSON literal, so where no current instance holds one, the literal
//! readings alone are left out the same way.
//!
//! The guard holds each Attribute at one [`GuardLevel`], `Object` where a term
//! of it reads a structured value or a `languageMap` and `Literal` where its
//! terms read only a JSON literal in `value_object`. A statement that leaves
//! readings out reads [`ValueObjectGuard::held`] beside it, in the same
//! snapshot, and answers nothing from the narrowed reading when the guard finds
//! what it probes for. A count whose guard finds it reads which guarded
//! Attributes hold an Object value and whether a JSON literal is among them
//! ([`ValueObjectGuard::holders`]), and walks again behind the guard of the
//! rest ([`ValueObjectGuard::without`]), where an Attribute holding Object
//! values and no literal stays guarded at the `Literal` level.
//!
//! Only a comparison of a top-level instance's own value is guarded. A member
//! path, a target language, a sub-attribute and an existence test keep every
//! reading, and so does a history scan, whose rows the guard does not read.

use crate::{
    q_predicate::{
        instance_row::InstanceRow,
        instance_scan::InstanceScan,
        json_literal_target::{compares_with_json, holds_json_literal},
        own_value_arms::orders_language_strings,
        projection_probe::Ca,
        resolved_filter::{ResolvedFilter, ResolvedTerm},
    },
    query_names::QueryNames,
    written_instance_keys::{holding_kind, instance_of, literal_key},
};
use andromeda_ngsi_ld_query::filter::reading::{
    filter_reading::FilterReading,
    operand::Operand,
    scalar_test::ScalarTest,
    term_reading::Test,
    terminal::Terminal,
};
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::{
    branch::qualified,
    literal::{false_literal, int_literal, true_literal},
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, value_kind::ValueKind};
use sea_query::{DynIden, Expr, ExprTrait, Query, SelectStatement, SimpleExpr, UnionType};
use std::cmp::Reverse;

/// The readings of `value_object` a guard leaves out of the terms of one
/// Attribute, and so what its probe asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GuardLevel {
    /// The JSON literal readings alone, behind a probe for a current instance
    /// holding a JSON literal.
    Literal,
    /// Every reading of `value_object` (a structured value, a `languageMap`
    /// and a JSON literal), behind a probe for a current instance holding an
    /// Object value. A JSON literal is an Object value, so this level covers
    /// the `Literal` one.
    Object,
}

/// Which readings of `value_object` a comparison of an own value reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueObjectReading {
    /// Every reading.
    Read,
    /// Every reading but the JSON literal, which a statement leaves out only
    /// behind a guard that finds no JSON literal among the instances it reads.
    LiteralLeftOut,
    /// No reading of `value_object`, which a statement leaves out only behind
    /// a guard that finds no Object value among the instances it reads.
    LeftOut,
}

impl ValueObjectReading {
    /// How a comparison of `term`'s own value over the instances `scan` reads
    /// `value_object`. It leaves out the readings the level of its Attribute
    /// in `guard` covers where the guard covers the term and the scan reads
    /// current rows, which are the rows the guard reads.
    pub(crate) fn of(guard: Option<&ValueObjectGuard>, term: &ResolvedTerm<'_>, scan: &InstanceScan<'_>) -> ValueObjectReading {
        match (guard, scan) {
            (Some(guard), InstanceScan::Current(_) | InstanceScan::Walked(_)) => guard.level_of(term).map_or(ValueObjectReading::Read, |level| match level {
                GuardLevel::Literal => ValueObjectReading::LiteralLeftOut,
                GuardLevel::Object => ValueObjectReading::LeftOut,
            }),
            (Some(_), InstanceScan::History(_)) | (None, InstanceScan::Current(_) | InstanceScan::Walked(_) | InstanceScan::History(_)) => {
                ValueObjectReading::Read
            }
        }
    }

    /// `literal`, a reading of the JSON literal, where the comparison reads
    /// it.
    pub(crate) fn kept_literal<T>(self, literal: Option<T>) -> Option<T> {
        match self {
            ValueObjectReading::Read => literal,
            ValueObjectReading::LiteralLeftOut | ValueObjectReading::LeftOut => None,
        }
    }

    /// `reading`, a reading of a structured value or of the strings of a
    /// `languageMap`, where the comparison reads it.
    pub(crate) fn kept_object<T>(self, reading: Option<T>) -> Option<T> {
        match self {
            ValueObjectReading::Read | ValueObjectReading::LiteralLeftOut => reading,
            ValueObjectReading::LeftOut => None,
        }
    }
}

/// What a guarded Attribute holding an Object value holds, as the read of the
/// holders finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldObjects {
    /// Object values, none of them a JSON literal.
    WithoutLiteral,
    /// Object values, a JSON literal among them.
    WithLiteral,
}

/// A guarded Attribute some current instance of which holds what its probe
/// asks for, one row of [`ValueObjectGuard::holders`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    /// The Attribute's key.
    pub attribute: AttributeNameKey,
    /// What its current instances hold.
    pub holds: HeldObjects,
}

/// One Attribute a guard covers, at the level its terms need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GuardedAttribute {
    /// The Attribute's key.
    attribute: AttributeNameKey,
    /// The readings the guard leaves out of its terms.
    level: GuardLevel,
}

/// The Attributes a `q` compares the own value of on a top-level current
/// instance under a test that reads `value_object`, including the one a
/// Linked Entity hop lands on, each at the level its terms need, whose
/// readings of `value_object` a statement may leave out behind
/// [`ValueObjectGuard::held`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueObjectGuard {
    /// The guarded Attributes, ascending by key, each once, never empty.
    attributes: Vec<GuardedAttribute>,
}

impl ValueObjectGuard {
    /// The guard of `reading`, its names resolved through `names`; `None`
    /// when the filter holds for no Entity or compares the own value of no
    /// Attribute a guard covers. An Attribute takes the highest level any of
    /// its terms needs.
    #[must_use]
    pub fn of(reading: &FilterReading, names: &QueryNames) -> Option<ValueObjectGuard> {
        let resolved = ResolvedFilter::of(reading, names)?;
        let mut attributes = guarded_attributes(&resolved);
        attributes.sort_unstable_by_key(|guarded| (guarded.attribute.get(), Reverse(guarded.level)));
        attributes.dedup_by_key(|guarded| guarded.attribute);
        let attributes = attributes;
        (!attributes.is_empty()).then_some(ValueObjectGuard { attributes })
    }

    /// The level of each guarded Attribute, in key order.
    pub fn levels(&self) -> impl Iterator<Item = GuardLevel> + '_ {
        self.attributes.iter().map(|guarded| guarded.level)
    }

    /// The level at which the guard covers the readings of `term`, `None`
    /// where it covers none.
    fn level_of(&self, term: &ResolvedTerm<'_>) -> Option<GuardLevel> {
        let (attribute, _) = guarded_attribute(term)?;
        self.attributes
            .iter()
            .find(|guarded| guarded.attribute == attribute)
            .map(|guarded| guarded.level)
    }

    /// Whether some current instance of a guarded Attribute holds what the
    /// probe of its level asks for, in the branch `schema` (`None` for the
    /// live branch), as one uncorrelated `EXISTS` per Attribute, disjoined.
    ///
    /// Each probe reads every instance of its Attribute, standing or not, and
    /// names its Attribute by the key written into the statement, beside the
    /// value kind a row holding `value_object` records, so a generic plan
    /// prices it from the statistics on the pair. An `EXISTS` is planned for
    /// its first row, and the GIN index `idx_ca_value_object` yields every
    /// instance of an Attribute holding Object values, so each probe has a
    /// partial index of its own, keyed by the Attribute, whose predicate its
    /// conditions imply. `idx_ca_object_kind` holds the instances holding an
    /// Object value, `idx_ca_json_literal` those holding a JSON literal. A
    /// probe then reads at most what it asks for of its own Attribute. Neither
    /// answers an `= ANY` of an array, so each Attribute is a probe of its
    /// own.
    #[must_use]
    pub fn held(&self, schema: Option<&DynIden>) -> SimpleExpr {
        self.attributes
            .iter()
            .map(|guarded| match guarded.level {
                GuardLevel::Literal => holds_literal(guarded.attribute, schema),
                GuardLevel::Object => holds_object(guarded.attribute, schema),
            })
            .reduce(ExprTrait::or)
            .unwrap_or_else(false_literal)
    }

    /// The guarded Attributes some current instance of which holds what the
    /// probe of its level asks for, in the branch `schema` (`None` for the
    /// live branch), one row per such Attribute holding its key and whether a
    /// current instance of it holds a JSON literal ([`HeldObjects`]).
    ///
    /// A `UNION ALL` of one arm per Attribute, each probe the one
    /// [`ValueObjectGuard::held`] disjoins, its key written into the
    /// statement, so each arm is read as cheaply as the guard. An arm at the
    /// `Object` level is `SELECT <key>, EXISTS (<literal probe>) WHERE
    /// <object probe>`, one at the `Literal` level
    /// `SELECT <key>, TRUE WHERE <literal probe>`.
    #[must_use]
    pub fn holders(&self, schema: Option<&DynIden>) -> SelectStatement {
        self.attributes
            .iter()
            .map(|guarded| {
                let key = literal_key(guarded.attribute);
                let literal = holds_literal(guarded.attribute, schema);
                match guarded.level {
                    GuardLevel::Literal => Query::select().expr(key).expr(true_literal()).and_where(literal).take(),
                    GuardLevel::Object => Query::select()
                        .expr(key)
                        .expr(literal)
                        .and_where(holds_object(guarded.attribute, schema))
                        .take(),
                }
            })
            .reduce(|mut arms, arm| {
                arms.union(UnionType::All, arm);
                arms
            })
            .unwrap_or_else(|| Query::select().expr(int_literal(0)).expr(false_literal()).and_where(false_literal()).take())
    }

    /// The guard of what this guard still covers once `holders` are known to
    /// hold what their probes ask for; `None` when nothing is left to guard.
    ///
    /// A holder holding a JSON literal leaves the guard. A holder holding
    /// Object values and no literal is guarded at the `Literal` level, its
    /// structured and `languageMap` readings kept and its literal readings
    /// left out behind the literal probe. A walk behind the result reads the
    /// rest behind their own probes, in its own snapshot, so a value written
    /// into one of them after `holders` was read trips it.
    #[must_use]
    pub fn without(&self, holders: &[Holder]) -> Option<ValueObjectGuard> {
        let attributes: Vec<GuardedAttribute> = self
            .attributes
            .iter()
            .filter_map(
                |guarded| match holders.iter().find(|holder| holder.attribute == guarded.attribute).map(|holder| holder.holds) {
                    None => Some(*guarded),
                    Some(HeldObjects::WithoutLiteral) => Some(GuardedAttribute {
                        level: GuardLevel::Literal,
                        ..*guarded
                    }),
                    Some(HeldObjects::WithLiteral) => None,
                },
            )
            .collect();
        (!attributes.is_empty()).then_some(ValueObjectGuard { attributes })
    }
}

/// Whether some current instance of the Attribute keyed `attribute`, in the
/// branch `schema`, holds an Object value.
fn holds_object(attribute: AttributeNameKey, schema: Option<&DynIden>) -> SimpleExpr {
    let probe = Query::select()
        .expr(int_literal(1))
        .from(qualified(schema, CurrentAttributes::Table).alias(Ca))
        .and_where(instance_of(attribute))
        .and_where(holding_kind(ValueKind::Object))
        .take();
    Expr::exists(probe)
}

/// Whether some current instance of the Attribute keyed `attribute`, in the
/// branch `schema`, holds a JSON literal.
fn holds_literal(attribute: AttributeNameKey, schema: Option<&DynIden>) -> SimpleExpr {
    let probe = Query::select()
        .expr(int_literal(1))
        .from(qualified(schema, CurrentAttributes::Table).alias(Ca))
        .and_where(instance_of(attribute))
        .and_where(holding_kind(ValueKind::Object))
        .and_where(holds_json_literal(InstanceRow::Current))
        .take();
    Expr::exists(probe)
}

/// Every Attribute a term of `filter` compares the own value of on a
/// top-level instance, at the level the term needs, in the order the terms
/// are written.
fn guarded_attributes(filter: &ResolvedFilter<'_>) -> Vec<GuardedAttribute> {
    match filter {
        ResolvedFilter::All(children) | ResolvedFilter::Any(children) => children.iter().flat_map(guarded_attributes).collect(),
        ResolvedFilter::Term(term) => guarded_attribute(term)
            .map(|(attribute, level)| GuardedAttribute { attribute, level })
            .into_iter()
            .collect(),
    }
}

/// The key of the Attribute whose readings of `value_object` a guard can
/// cover in `term`, the one whose own value it compares on a top-level
/// instance past any hop under a test that reads `value_object`, and the
/// level those readings need; `None` for every other term.
fn guarded_attribute(term: &ResolvedTerm<'_>) -> Option<(AttributeNameKey, GuardLevel)> {
    let reading = term.term();
    match (reading.terminal(), reading.test()) {
        (Terminal::OwnValue, Test::Value(value)) if term.chain().is_empty() => level_needed(value.test()).map(|level| (term.attribute(), level)),
        (
            Terminal::OwnValue | Terminal::InstanceMember(_) | Terminal::Language { .. } | Terminal::Members(_) | Terminal::ByFamily { .. },
            Test::Value(_) | Test::Exists | Test::Names(_),
        ) => None,
    }
}

/// The level a comparison of an own value under `test` needs. An equality
/// needs `Object`, as it reads a structured value for every operand, and so
/// does a pattern, which reads a `languageMap`. An ordering and a range need
/// `Object` where their operand or lower bound reads a `languageMap`,
/// `Literal` where it reads only a JSON literal, and nothing for a time
/// value, which reads neither.
fn level_needed(test: &ScalarTest) -> Option<GuardLevel> {
    match test {
        ScalarTest::EqualsAny(_) | ScalarTest::Matches(_) => Some(GuardLevel::Object),
        ScalarTest::Ordered { operand, .. } => bound_level(operand),
        ScalarTest::Within(interval) => bound_level(interval.min()),
        ScalarTest::Unsatisfiable => None,
    }
}

/// The level an ordering against `operand`, or a range with `operand` as its
/// lower bound, needs.
fn bound_level(operand: &Operand) -> Option<GuardLevel> {
    if orders_language_strings(operand) {
        Some(GuardLevel::Object)
    } else {
        compares_with_json(operand).then_some(GuardLevel::Literal)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        q_predicate::{
            lowered_filter::reading_of,
            value_object_guard::{GuardLevel, HeldObjects, Holder, ValueObjectGuard},
        },
        query_names::QueryNames,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, IntoIden, PostgresQueryBuilder, Query};

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [
                    ("speed", 7),
                    ("name", 14),
                    ("address", 15),
                    ("label", 40),
                    ("temperature", 12),
                    ("isParkedIn", 19),
                    ("category", 20),
                ]
                .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            ..QueryNames::default()
        }
    }

    fn guard_of(q: &str) -> Option<ValueObjectGuard> {
        ValueObjectGuard::of(&reading_of(q), &names())
    }

    /// The keys `q` guards, each with its level, `None` when it guards
    /// nothing.
    fn guarded(q: &str) -> Option<Vec<(i32, GuardLevel)>> {
        levels(guard_of(q))
    }

    /// The keys `guard` covers, each with its level, `None` for no guard.
    fn levels(guard: Option<ValueObjectGuard>) -> Option<Vec<(i32, GuardLevel)>> {
        guard.map(|guard| guard.attributes.iter().map(|guarded| (guarded.attribute.get(), guarded.level)).collect())
    }

    fn holder(attribute: i32, holds: HeldObjects) -> Holder {
        Holder {
            attribute: AttributeNameKey::from(attribute),
            holds,
        }
    }

    /// Clause 4.9 includes the operand of an equality in a target value that
    /// is an array, which `value_object` holds.
    #[test]
    fn an_equality_guards_its_attribute_at_the_object_level() {
        assert_eq!(guarded("\"https://example.com/name\"==\"a\""), Some(vec![(14, GuardLevel::Object)]));
    }

    /// No `languageMap` string orders against a number.
    #[test]
    fn a_numeric_ordering_guards_its_attribute_at_the_literal_level() {
        for q in ["\"https://example.com/speed\">100", "\"https://example.com/speed\"==1..5"] {
            assert_eq!(guarded(q), Some(vec![(7, GuardLevel::Literal)]), "{q}");
        }
    }

    /// Clause 4.9 makes each string of a `languageMap` a String target value.
    #[test]
    fn a_string_ordering_or_range_guards_at_the_object_level() {
        for q in ["\"https://example.com/name\">\"a\"", "\"https://example.com/name\"==\"a\"..\"c\""] {
            assert_eq!(guarded(q), Some(vec![(14, GuardLevel::Object)]), "{q}");
        }
    }

    #[test]
    fn a_pattern_and_its_complement_guard_at_the_object_level() {
        for q in ["\"https://example.com/name\"~=\"^a\"", "\"https://example.com/name\"!~=\"^a\""] {
            assert_eq!(guarded(q), Some(vec![(14, GuardLevel::Object)]), "{q}");
        }
    }

    #[test]
    fn every_inequality_guards_its_attribute_at_the_object_level() {
        for q in ["\"https://example.com/speed\"!=1", "\"https://example.com/name\"!=\"a\""] {
            assert!(
                guarded(q).is_some_and(|levels| levels.iter().all(|(_, level)| *level == GuardLevel::Object)),
                "{q}"
            );
        }
    }

    /// An equality with a time value includes it in a structured value, while
    /// no `languageMap` string and no JSON literal orders against one, since
    /// nothing in a JSON literal declares a datatype.
    #[test]
    fn a_time_value_equality_guards_at_the_object_level_and_a_time_ordering_or_range_guards_nothing() {
        for q in [
            "\"https://example.com/speed\"==2024-01-15T12:00:00Z",
            "\"https://example.com/speed\"==2024-01-15T12:00:00Z,5",
        ] {
            assert_eq!(guarded(q), Some(vec![(7, GuardLevel::Object)]), "{q}");
        }
        for q in [
            "\"https://example.com/speed\">2024-01-15T12:00:00Z",
            "\"https://example.com/speed\"==2024-01-15T12:00:00Z..2024-02-15T12:00:00Z",
        ] {
            assert_eq!(guarded(q), None, "{q}");
        }
    }

    #[test]
    fn an_attribute_takes_the_highest_level_its_terms_need() {
        assert_eq!(
            guarded("\"https://example.com/speed\">1;\"https://example.com/speed\"==5"),
            Some(vec![(7, GuardLevel::Object)])
        );
    }

    #[test]
    fn existence_guards_nothing() {
        assert_eq!(guarded("\"https://example.com/speed\""), None);
    }

    #[test]
    fn a_sub_attribute_comparison_guards_nothing() {
        assert_eq!(guarded("\"https://example.com/address\".\"https://example.com/label\">5"), None);
    }

    #[test]
    fn a_member_path_guards_nothing() {
        for q in [
            "\"https://example.com/address\"[street]==\"x\"",
            "\"https://example.com/address\"[street.number]>5",
        ] {
            assert_eq!(guarded(q), None, "{q}");
        }
    }

    #[test]
    fn a_linked_entity_hop_guards_the_attribute_it_lands_on() {
        assert_eq!(
            guarded("\"https://example.com/isParkedIn\"{\"https://example.com/category\"}==\"commercial\""),
            Some(vec![(20, GuardLevel::Object)])
        );
    }

    #[test]
    fn each_attribute_is_guarded_once_in_key_order_across_a_conjunction_and_a_disjunction() {
        assert_eq!(
            guarded(
                "\"https://example.com/temperature\">1;(\"https://example.com/speed\"<5|\"https://example.com/temperature\"==3);\"https://example.com/speed\"!=2"
            ),
            Some(vec![(7, GuardLevel::Object), (12, GuardLevel::Object)])
        );
    }

    /// A term naming an unrecorded Attribute holds for no Entity, so a
    /// disjunction is its other arms and a conjunction holds for none.
    #[test]
    fn an_unrecorded_attribute_drops_from_a_disjunction_and_folds_a_conjunction() {
        assert_eq!(
            guarded("\"https://example.com/speed\">1|\"https://example.com/never-written\"==2"),
            Some(vec![(7, GuardLevel::Literal)])
        );
        assert_eq!(guarded("\"https://example.com/speed\">1;\"https://example.com/never-written\"==2"), None);
    }

    /// `q=name=="a"|speed>1`, guarding `speed` (7) at the `Literal` level and
    /// `name` (14) at the `Object` one.
    fn speed_and_name() -> ValueObjectGuard {
        guard_of("\"https://example.com/name\"==\"a\"|\"https://example.com/speed\">1").expect("two own values compared")
    }

    #[test]
    fn the_guard_probes_each_attribute_at_its_level() {
        assert_statement_snapshot!(
            "value-object-guard-the-guard-probes-each-attribute-at-its-level",
            Query::select().expr(speed_and_name().held(None)).take()
        );
    }

    /// A generic plan sees a bound value as unknown, so each key and the value
    /// kind are written into the statement, where the statistics on the pair
    /// price the probe.
    #[test]
    fn the_guard_writes_each_key_and_the_object_value_kind_into_the_statement() {
        let guard = guard_of("\"https://example.com/speed\">1;(\"https://example.com/name\"~=\"^a\"|\"https://example.com/temperature\"==2)")
            .expect("three own values compared");
        let statement = Query::select().expr(guard.held(None)).take();
        let (_, values) = statement.build(PostgresQueryBuilder);
        assert!(values.0.is_empty(), "{values:?}");
        assert_statement_snapshot!(
            "value-object-guard-the-guard-writes-each-key-and-the-object-value-kind-into-the-statement",
            statement
        );
    }

    #[test]
    fn the_object_probe_writes_the_key_and_the_object_value_kind_into_the_statement() {
        let guard = guard_of("\"https://example.com/name\"==\"a\"").expect("an own value compared");
        let statement = Query::select().expr(guard.held(None)).take();
        let (_, values) = statement.build(PostgresQueryBuilder);
        assert!(values.0.is_empty(), "{values:?}");
        assert_statement_snapshot!(
            "value-object-guard-the-object-probe-writes-the-key-and-the-object-value-kind-into-the-statement",
            statement
        );
    }

    #[test]
    fn the_guard_reads_the_attributes_of_its_branch() {
        let guard = guard_of("\"https://example.com/speed\">100").expect("an own value compared");
        let schema = Alias::new("snapshot_1").into_iden();
        assert_statement_snapshot!(
            "value-object-guard-the-guard-reads-the-attributes-of-its-branch",
            Query::select().expr(guard.held(Some(&schema))).take()
        );
    }

    /// Each key is written into the statement, as the guard writes it, so the
    /// read binds no value.
    #[test]
    fn the_holders_read_returns_each_holder_and_whether_it_holds_a_literal() {
        let statement = speed_and_name().holders(None);
        let (_, values) = statement.build(PostgresQueryBuilder);
        assert!(values.0.is_empty(), "{values:?}");
        assert_statement_snapshot!(
            "value-object-guard-the-holders-read-returns-each-holder-and-whether-it-holds-a-literal",
            statement
        );
    }

    #[test]
    fn the_holders_read_reads_the_attributes_of_its_branch() {
        let schema = Alias::new("snapshot_1").into_iden();
        assert_statement_snapshot!(
            "value-object-guard-the-holders-read-reads-the-attributes-of-its-branch",
            speed_and_name().holders(Some(&schema))
        );
    }

    #[test]
    fn an_object_holder_without_a_literal_is_guarded_at_the_literal_level() {
        assert_eq!(
            levels(speed_and_name().without(&[holder(14, HeldObjects::WithoutLiteral)])),
            Some(vec![(7, GuardLevel::Literal), (14, GuardLevel::Literal)])
        );
    }

    #[test]
    fn an_object_holder_with_a_literal_leaves_the_guard() {
        assert_eq!(
            levels(speed_and_name().without(&[holder(14, HeldObjects::WithLiteral)])),
            Some(vec![(7, GuardLevel::Literal)])
        );
    }

    #[test]
    fn a_literal_holder_leaves_the_guard() {
        assert_eq!(
            levels(speed_and_name().without(&[holder(7, HeldObjects::WithLiteral)])),
            Some(vec![(14, GuardLevel::Object)])
        );
    }

    #[test]
    fn a_guard_without_every_holder_guards_nothing() {
        assert_eq!(
            levels(speed_and_name().without(&[holder(7, HeldObjects::WithLiteral), holder(14, HeldObjects::WithLiteral)])),
            None
        );
    }

    #[test]
    fn a_holder_the_guard_does_not_cover_changes_nothing() {
        assert_eq!(
            levels(speed_and_name().without(&[holder(40, HeldObjects::WithLiteral)])),
            levels(Some(speed_and_name()))
        );
    }
}
