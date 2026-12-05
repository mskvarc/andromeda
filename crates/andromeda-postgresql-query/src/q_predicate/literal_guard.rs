//! The Attributes whose own values a count reads without the JSON literal
//! reading, and the guard that tells whether it may.
//!
//! `q` reads a JSON literal Property value by the JSON it holds, so every
//! comparison of an own value carries a literal reading beside its typed one,
//! and in a walk the literal reading joins the typed index test in an `OR`.
//! Every literal reading of an own value implies that the instance's own value
//! is a JSON literal, so where no current instance of an Attribute holds one,
//! each literal reading of that Attribute's current rows is FALSE, never NULL,
//! on every row. Left out of its disjunction it then changes no result under
//! either polarity, the complements of `!=` and `!~=` included. A statement
//! that leaves it out reads [`LiteralGuard::held`] beside it, in the same
//! snapshot, and answers nothing from the narrowed reading when the guard
//! finds a JSON literal. A count whose guard finds one reads which guarded
//! Attributes hold a literal ([`LiteralGuard::holders`]) and walks again,
//! keeping the literal readings of those alone, behind the guard of the rest
//! ([`LiteralGuard::without`]).
//!
//! Only a comparison of a top-level instance's own value that reads a JSON
//! literal is guarded. A comparison with a time value reads none, and a member
//! path, a target language, a sub-attribute and an existence test keep every
//! reading, and so does a history scan, whose rows the guard does not read.

use crate::{
    q_predicate::{
        instance_row::InstanceRow,
        instance_scan::InstanceScan,
        json_literal_target::{holds_json_literal, reads_literal},
        projection_probe::Ca,
        resolved_filter::{ResolvedFilter, ResolvedTerm},
    },
    query_names::QueryNames,
    written_instance_keys::{holding_kind, instance_of, literal_key},
};
use andromeda_ngsi_ld_query::filter::reading::{filter_reading::FilterReading, term_reading::Test, terminal::Terminal};
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::{
    branch::qualified,
    literal::{false_literal, int_literal},
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, value_kind::ValueKind};
use sea_query::{DynIden, Expr, ExprTrait, Query, SelectStatement, SimpleExpr, UnionType};

/// Whether a comparison of an own value reads the JSON literal a Property may
/// hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiteralReading {
    /// The comparison reads the JSON literal beside the typed value.
    Read,
    /// The comparison leaves the JSON literal out, which a statement does only
    /// behind a guard that finds no JSON literal among the instances it reads.
    LeftOut,
}

impl LiteralReading {
    /// How a comparison of `term`'s own value over the instances `scan` reads
    /// the JSON literal: left out where `guard` covers the term and the scan
    /// reads current rows, which are the rows the guard reads.
    pub(crate) fn of(guard: Option<&LiteralGuard>, term: &ResolvedTerm<'_>, scan: &InstanceScan<'_>) -> LiteralReading {
        match (guard, scan) {
            (Some(guard), InstanceScan::Current(_) | InstanceScan::Walked(_)) if guard.covers(term) => LiteralReading::LeftOut,
            (Some(_) | None, InstanceScan::Current(_) | InstanceScan::Walked(_) | InstanceScan::History(_)) => LiteralReading::Read,
        }
    }

    /// `literal`, a reading of the JSON literal, where the comparison reads it.
    pub(crate) fn kept<T>(self, literal: Option<T>) -> Option<T> {
        match self {
            LiteralReading::Read => literal,
            LiteralReading::LeftOut => None,
        }
    }
}

/// The Attributes a `q` compares the own value of on a top-level current
/// instance under a test that reads a JSON literal, including the one a
/// Linked Entity hop lands on, whose JSON literal readings a statement may
/// leave out behind [`LiteralGuard::held`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiteralGuard {
    /// The keys of the guarded Attributes, ascending, each once, never empty.
    attributes: Vec<AttributeNameKey>,
}

impl LiteralGuard {
    /// The guard of `reading`, its names resolved through `names`; `None`
    /// when the filter holds for no Entity or compares the own value of no
    /// Attribute a guard covers.
    #[must_use]
    pub fn of(reading: &FilterReading, names: &QueryNames) -> Option<LiteralGuard> {
        let resolved = ResolvedFilter::of(reading, names)?;
        let mut attributes = guarded_attributes(&resolved);
        attributes.sort_unstable_by_key(|attribute| attribute.get());
        attributes.dedup();
        let attributes = attributes;
        (!attributes.is_empty()).then_some(LiteralGuard { attributes })
    }

    /// Whether the guard covers the JSON literal reading of `term`.
    pub(crate) fn covers(&self, term: &ResolvedTerm<'_>) -> bool {
        guarded_attribute(term).is_some_and(|attribute| self.attributes.contains(&attribute))
    }

    /// Whether some current instance of a guarded Attribute holds a JSON
    /// literal, in the branch `schema` (`None` for the live branch): one
    /// uncorrelated `EXISTS` per Attribute, disjoined.
    ///
    /// Each probe reads every instance of its Attribute, standing or not, and
    /// names its Attribute by the key written into the statement, beside the
    /// value kind a row holding `value_object` records, so a generic plan
    /// prices it from the statistics on the pair. An `EXISTS` is planned for
    /// its first row from an estimate of the literals that PostgreSQL takes as
    /// independent of the Attribute, which makes walking the grain index of an
    /// Attribute that holds many values in `value_object` and no literal look
    /// quickest. The probe's conditions imply the predicate of
    /// `idx_ca_json_literal`, which holds only the JSON literal instances,
    /// keyed by the Attribute, so a path through it, or through the GIN index
    /// `idx_ca_value_object` beside it, reads at most the Attribute's own
    /// literals. The GIN index answers no `= ANY` of an array, so each
    /// Attribute is a probe of its own.
    #[must_use]
    pub fn held(&self, schema: Option<&DynIden>) -> SimpleExpr {
        self.attributes
            .iter()
            .map(|attribute| held_by(*attribute, schema))
            .reduce(ExprTrait::or)
            .unwrap_or_else(false_literal)
    }

    /// The guarded Attributes some current instance of which holds a JSON
    /// literal, in the branch `schema` (`None` for the live branch): one row
    /// per such Attribute, its key in the one column.
    ///
    /// A `UNION ALL` of `SELECT <key> WHERE <probe>`, one arm per Attribute,
    /// each probe the one [`LiteralGuard::held`] disjoins, its key written into
    /// the statement, so each arm is read as cheaply as the guard.
    #[must_use]
    pub fn holders(&self, schema: Option<&DynIden>) -> SelectStatement {
        self.attributes
            .iter()
            .map(|attribute| Query::select().expr(literal_key(*attribute)).and_where(held_by(*attribute, schema)).take())
            .reduce(|mut arms, arm| {
                arms.union(UnionType::All, arm);
                arms
            })
            .unwrap_or_else(|| Query::select().expr(int_literal(0)).and_where(false_literal()).take())
    }

    /// The guard of the Attributes this guard covers that `holders` does not
    /// name; `None` when it names every one.
    ///
    /// A walk behind it keeps the literal readings of `holders`, which it does
    /// not cover, and leaves out the rest behind their own probes, in its own
    /// snapshot, so a literal written into one of them after `holders` was
    /// read trips it.
    #[must_use]
    pub fn without(&self, holders: &[AttributeNameKey]) -> Option<LiteralGuard> {
        let attributes: Vec<AttributeNameKey> = self.attributes.iter().copied().filter(|attribute| !holders.contains(attribute)).collect();
        (!attributes.is_empty()).then_some(LiteralGuard { attributes })
    }
}

/// Whether some current instance of the Attribute keyed `attribute`, in the
/// branch `schema`, holds a JSON literal.
fn held_by(attribute: AttributeNameKey, schema: Option<&DynIden>) -> SimpleExpr {
    let probe = Query::select()
        .expr(int_literal(1))
        .from(qualified(schema, CurrentAttributes::Table).alias(Ca))
        .and_where(instance_of(attribute))
        .and_where(holding_kind(ValueKind::Object))
        .and_where(holds_json_literal(InstanceRow::Current))
        .take();
    Expr::exists(probe)
}

/// The key of every Attribute a term of `filter` compares the own value of
/// on a top-level instance, in the order the terms are written.
fn guarded_attributes(filter: &ResolvedFilter<'_>) -> Vec<AttributeNameKey> {
    match filter {
        ResolvedFilter::All(children) | ResolvedFilter::Any(children) => children.iter().flat_map(guarded_attributes).collect(),
        ResolvedFilter::Term(term) => guarded_attribute(term).into_iter().collect(),
    }
}

/// The key of the Attribute whose JSON literal reading a guard can cover in
/// `term`: the one whose own value it compares on a top-level instance, past
/// any hop, under a test that reads a JSON literal; `None` for every other
/// term, a comparison with a time value included, which reads none.
fn guarded_attribute(term: &ResolvedTerm<'_>) -> Option<AttributeNameKey> {
    let reading = term.term();
    match (reading.terminal(), reading.test()) {
        (Terminal::OwnValue, Test::Value(value)) if term.chain().is_empty() && reads_literal(value.test()) => Some(term.attribute()),
        (
            Terminal::OwnValue | Terminal::InstanceMember(_) | Terminal::Language { .. } | Terminal::Members(_) | Terminal::ByFamily { .. },
            Test::Value(_) | Test::Exists,
        ) => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        q_predicate::{literal_guard::LiteralGuard, lowered_filter::reading_of},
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

    /// The keys `q` guards, `None` when it guards nothing.
    fn guarded(q: &str) -> Option<Vec<i32>> {
        keys(LiteralGuard::of(&reading_of(q), &names()))
    }

    /// The keys `guard` covers, `None` for no guard.
    fn keys(guard: Option<LiteralGuard>) -> Option<Vec<i32>> {
        guard.map(|guard| guard.attributes.iter().map(|attribute| attribute.get()).collect())
    }

    #[test]
    fn an_own_value_ordering_guards_its_attribute() {
        assert_eq!(guarded("\"https://example.com/speed\">100"), Some(vec![7]));
    }

    #[test]
    fn every_own_value_comparison_guards_its_attribute() {
        for q in [
            "\"https://example.com/speed\"==1",
            "\"https://example.com/speed\"==1..5",
            "\"https://example.com/name\"~=\"^a\"",
            "\"https://example.com/speed\"!=1",
            "\"https://example.com/name\"!~=\"^a\"",
            "\"https://example.com/speed\">=1",
        ] {
            assert!(guarded(q).is_some_and(|keys| keys.len() == 1), "{q}");
        }
    }

    /// No JSON literal compares with a time value, so such a comparison reads
    /// no literal, while a value list holding one other operand does.
    #[test]
    fn a_comparison_with_a_time_value_guards_nothing() {
        for q in [
            "\"https://example.com/speed\">2024-01-15T12:00:00Z",
            "\"https://example.com/speed\"==2024-01-15T12:00:00Z",
            "\"https://example.com/speed\"==2024-01-15T12:00:00Z..2024-02-15T12:00:00Z",
        ] {
            assert_eq!(guarded(q), None, "{q}");
        }
        assert_eq!(guarded("\"https://example.com/speed\"==2024-01-15T12:00:00Z,5"), Some(vec![7]));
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
            Some(vec![20])
        );
    }

    #[test]
    fn each_attribute_is_guarded_once_in_key_order_across_a_conjunction_and_a_disjunction() {
        assert_eq!(
            guarded(
                "\"https://example.com/temperature\">1;(\"https://example.com/speed\"<5|\"https://example.com/temperature\"==3);\"https://example.com/speed\"!=2"
            ),
            Some(vec![7, 12])
        );
    }

    /// A term naming an unrecorded Attribute holds for no Entity, so a
    /// disjunction is its other arms and a conjunction holds for none.
    #[test]
    fn an_unrecorded_attribute_drops_from_a_disjunction_and_folds_a_conjunction() {
        assert_eq!(
            guarded("\"https://example.com/speed\">1|\"https://example.com/never-written\"==2"),
            Some(vec![7])
        );
        assert_eq!(guarded("\"https://example.com/speed\">1;\"https://example.com/never-written\"==2"), None);
    }

    #[test]
    fn the_guard_probes_each_attribute_for_a_json_literal() {
        let guard =
            LiteralGuard::of(&reading_of("\"https://example.com/temperature\">1|\"https://example.com/speed\"<5"), &names()).expect("two own values compared");
        assert_statement_snapshot!(
            "literal-guard-the-guard-probes-each-attribute-for-a-json-literal",
            Query::select().expr(guard.held(None)).take()
        );
    }

    /// A generic plan sees a bound value as unknown, so each key and the value
    /// kind are written into the statement, where the statistics on the pair
    /// price the probe.
    #[test]
    fn the_guard_writes_each_key_and_the_object_value_kind_into_the_statement() {
        let guard = LiteralGuard::of(
            &reading_of("\"https://example.com/speed\">1;(\"https://example.com/name\"~=\"^a\"|\"https://example.com/temperature\"==2)"),
            &names(),
        )
        .expect("three own values compared");
        let statement = Query::select().expr(guard.held(None)).take();
        let (_, values) = statement.build(PostgresQueryBuilder);
        assert!(values.0.is_empty(), "{values:?}");
        assert_statement_snapshot!(
            "literal-guard-the-guard-writes-each-key-and-the-object-value-kind-into-the-statement",
            statement
        );
    }

    /// `q=temperature>1;speed<5`, guarding `speed` (7) and `temperature` (12).
    fn speed_and_temperature() -> LiteralGuard {
        LiteralGuard::of(&reading_of("\"https://example.com/temperature\">1;\"https://example.com/speed\"<5"), &names()).expect("two own values compared")
    }

    #[test]
    fn the_guard_without_its_holders_guards_the_rest() {
        assert_eq!(keys(speed_and_temperature().without(&[AttributeNameKey::from(12)])), Some(vec![7]));
    }

    #[test]
    fn a_guard_without_every_holder_guards_nothing() {
        assert_eq!(
            keys(speed_and_temperature().without(&[AttributeNameKey::from(7), AttributeNameKey::from(12)])),
            None
        );
    }

    #[test]
    fn a_holder_the_guard_does_not_cover_changes_nothing() {
        assert_eq!(keys(speed_and_temperature().without(&[AttributeNameKey::from(40)])), Some(vec![7, 12]));
    }

    /// Each key is written into the statement, as the guard writes it, so the
    /// read binds no value.
    #[test]
    fn the_holders_read_returns_each_guarded_attribute_holding_a_literal() {
        let statement = speed_and_temperature().holders(None);
        let (_, values) = statement.build(PostgresQueryBuilder);
        assert!(values.0.is_empty(), "{values:?}");
        assert_statement_snapshot!("literal-guard-the-holders-read-returns-each-guarded-attribute-holding-a-literal", statement);
    }

    #[test]
    fn the_holders_read_reads_the_attributes_of_its_branch() {
        let schema = Alias::new("snapshot_1").into_iden();
        assert_statement_snapshot!(
            "literal-guard-the-holders-read-reads-the-attributes-of-its-branch",
            speed_and_temperature().holders(Some(&schema))
        );
    }

    #[test]
    fn the_guard_reads_the_attributes_of_its_branch() {
        let guard = LiteralGuard::of(&reading_of("\"https://example.com/speed\">100"), &names()).expect("an own value compared");
        let schema = Alias::new("snapshot_1").into_iden();
        assert_statement_snapshot!(
            "literal-guard-the-guard-reads-the-attributes-of-its-branch",
            Query::select().expr(guard.held(Some(&schema))).take()
        );
    }
}
