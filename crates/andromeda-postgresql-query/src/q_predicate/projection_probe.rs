//! The correlated `EXISTS` probe over `current_attributes` that every value
//! predicate is wrapped in, and the alias it reads the instance rows under.
//!
//! One alias, one place: a predicate compiled here and a predicate compiled by
//! a linked-entity hop read the same relation under the same name, so a value
//! condition written against [`projection_column`] composes into either without
//! knowing which.

use crate::{
    dataset_predicate::dataset_condition,
    entity_row_refs::EntityRowRefs,
    q_predicate::instance_test::{InstanceTest, non_empty},
    standing_instant::instant_of,
};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::{
    boolean_test::boolean_test,
    literal::int_literal,
    pg_array::{is_any_of, is_none_of},
};
use andromeda_postgresql_stored_form::expiry::unexpired;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Condition, Expr as SeaExpr, ExprTrait, Iden, Query, SelectStatement, SimpleExpr};

/// The alias every value probe reads the `current_attributes` rows under.
#[derive(Iden, Clone, Copy)]
#[iden = "ca"]
pub struct Ca;

/// A `"ca"."column"` reference into the probe's instance rows.
#[must_use]
pub fn projection_column(column: CurrentAttributes) -> SimpleExpr {
    SeaExpr::col((Ca, column))
}

/// How the planner may evaluate a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeShape {
    /// A plain `EXISTS`, which the planner may turn into a semi-join driven
    /// from whichever value index it prices cheapest.
    Planned,
    /// A probe evaluated once per Entity the statement walks, in the order it
    /// walks them.
    ///
    /// A predicate on a sub-attribute is underestimated by the planner (its
    /// recheck and its row filters are priced as independent), so a semi-join
    /// it picks for a broad predicate visits every match. An `EXISTS` carrying
    /// an `OFFSET` is never pulled up into a join, so it stays a per-row probe
    /// that stops at its first row, and a page cut in walk order stops after
    /// the Entities it keeps.
    Walked,
    /// A probe of one Entity's own rows, read by its key: the value condition
    /// is a boolean test no value index answers.
    ///
    /// Left to the planner, a probe of a value it believes rare is read from
    /// the value indexes and keeps the Entity's rows afterwards, so every probe
    /// reads every row holding the value. Among 100 000 Entities an equality 50
    /// of them hold, believed to hold 2, costs 11.6 µs per probed Entity that
    /// way and about 1.7 µs read by the key.
    Keyed,
}

/// Wrap a value condition in the correlated `current_attributes` probe.
///
/// The probe is an `EXISTS` over the instance rows, narrowed to the
/// attribute's dictionary key and the value condition, and correlated on the
/// enclosing statement's entity key. The attribute-name test is added before
/// the value so its dictionary key binds ahead of the value's operands, and the
/// correlation is added last so it binds nothing after them. An instance whose
/// clause 4.22 `expiresAt` has passed is not probed at all.
///
/// With no value condition the probe answers presence alone, on the leading
/// `(entity_key, attribute_name_key)` columns of the clause 4.5.5 grain
/// constraint: an index-only lookup on the index the write path conflicts
/// against.
#[must_use]
pub fn exists_on_projection(id: AttributeNameKey, value: Condition, rows: &EntityRowRefs) -> Condition {
    probe(id, value, rows, ProbeShape::Planned)
}

/// [`exists_on_projection`] in the shape `shape` asks for.
pub(crate) fn probe(id: AttributeNameKey, value: Condition, rows: &EntityRowRefs, shape: ProbeShape) -> Condition {
    let value = non_empty(value).map(|value| shaped(value, shape));
    let mut probe = projection_probe(Condition::all().add(of_attribute(id)).add(standing(rows)).add_option(value), rows);
    match shape {
        ProbeShape::Planned | ProbeShape::Keyed => {}
        ProbeShape::Walked => {
            probe.offset(0);
        }
    }
    Condition::all().add(SeaExpr::exists(probe))
}

/// `value` as a probe of `shape` tests it: a keyed probe's value is a boolean
/// test no value index answers, every other probe's the condition itself.
fn shaped(value: Condition, shape: ProbeShape) -> Condition {
    match shape {
        ProbeShape::Planned | ProbeShape::Walked => value,
        ProbeShape::Keyed => Condition::all().add(boolean_test(SimpleExpr::from(value))),
    }
}

/// The correlated probe that holds when one current instance passes any of
/// `tests`, each read under its own attribute key, in the shape `shape` asks
/// for.
///
/// The attribute key moves into each test rather than narrowing the scan, so
/// every test is a conjunction the value index of its own column leads with,
/// and a planned probe can be driven from a bitmap over all of them.
#[must_use]
pub(crate) fn exists_any_on_projection(tests: Vec<InstanceTest>, rows: &EntityRowRefs, shape: ProbeShape) -> Condition {
    let any = tests.into_iter().fold(Condition::any(), |any, test| {
        let of_attribute = of_attribute(test.attribute);
        any.add(test.arm(of_attribute))
    });
    let any = shaped(any, shape);
    Condition::all().add(SeaExpr::exists(projection_probe(Condition::all().add(standing(rows)).add(any), rows)))
}

/// The correlated probe that holds when the Entity holds a current instance of
/// one of the attributes with the keys `attributes` in one of the `datasets`.
///
/// Both tests are on the grain the instance rows are unique by, so the probe
/// reads the Entity's own entries of its index.
#[must_use]
pub fn exists_among_on_projection(attributes: &[AttributeNameKey], datasets: &DatasetFilter, rows: &EntityRowRefs) -> Condition {
    let among = is_any_of(projection_column(CurrentAttributes::AttributeNameKey), attributes.iter().map(|key| key.get()));
    exists_in_datasets(among, datasets, rows)
}

/// The correlated probe that holds when the Entity holds a current instance of
/// an attribute other than those with the keys `set_apart` in one of the
/// `datasets`.
#[must_use]
pub fn exists_besides_on_projection(set_apart: &[AttributeNameKey], datasets: &DatasetFilter, rows: &EntityRowRefs) -> Condition {
    let besides = is_none_of(projection_column(CurrentAttributes::AttributeNameKey), set_apart.iter().map(|key| key.get()));
    exists_in_datasets(besides, datasets, rows)
}

/// The correlated probe that holds when the Entity holds a current instance in
/// one of the `datasets` whose attribute key passes `attribute`.
fn exists_in_datasets(attribute: SimpleExpr, datasets: &DatasetFilter, rows: &EntityRowRefs) -> Condition {
    let of_dataset = non_empty(dataset_condition(&projection_column(CurrentAttributes::DatasetKey), datasets));
    let filter = Condition::all().add(standing(rows)).add(attribute).add_option(of_dataset);
    Condition::all().add(SeaExpr::exists(projection_probe(filter, rows)))
}

/// An instance of the attribute with this dictionary key.
#[must_use]
pub fn of_attribute(id: AttributeNameKey) -> SimpleExpr {
    SeaExpr::expr(projection_column(CurrentAttributes::AttributeNameKey)).eq(id.get())
}

/// Clause 4.22: a past-due instance neither carries the attribute nor holds its
/// value, whether or not the sweep has deleted it yet, judged at the instant
/// `rows` stand at.
#[must_use]
pub fn standing(rows: &EntityRowRefs) -> SimpleExpr {
    unexpired(projection_column(CurrentAttributes::ExpiresAt), instant_of(rows.standing()))
}

/// The select over the instance rows that pass `filter`, correlated last on
/// the enclosing statement's entity key.
fn projection_probe(filter: Condition, rows: &EntityRowRefs) -> SelectStatement {
    let mut probe = Query::select();
    probe
        .expr(int_literal(1))
        .from(rows.table(CurrentAttributes::Table).alias(Ca))
        .cond_where(filter)
        .and_where(SeaExpr::expr(projection_column(CurrentAttributes::EntityKey)).eq(rows.entity_key_column()));
    probe.take()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        q_predicate::{
            instance_test::InstanceTest,
            projection_probe::{
                ProbeShape,
                exists_among_on_projection,
                exists_any_on_projection,
                exists_besides_on_projection,
                exists_on_projection,
                probe,
                projection_column,
            },
        },
    };
    use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
    use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use pretty_assertions::assert_eq;
    use sea_query::{Condition, ExprTrait, PostgresQueryBuilder, Query, SelectStatement};

    fn render(condition: Condition) -> SelectStatement {
        Query::select().column(Entities::Id).from(Entities::Table).cond_where(condition).to_owned()
    }

    /// A presence test carries no value condition at all, so the probe stays on
    /// the grain constraint's leading columns.
    #[test]
    fn a_presence_probe_tests_the_attribute_key_and_the_correlation_and_nothing_else() {
        assert_statement_snapshot!(
            "projection-probe-a-presence-probe-tests-the-attribute-key-and-the-correlation-and-nothing-else",
            render(exists_on_projection(
                AttributeNameKey::from(7),
                Condition::all(),
                &EntityRowRefs::unaliased(None)
            ))
        );
    }

    /// The value condition sits between the attribute key and the correlation,
    /// so its operands bind after the dictionary key and before nothing.
    #[test]
    fn a_value_probe_places_its_condition_between_the_attribute_key_and_the_correlation() {
        let value = Condition::all().add(projection_column(CurrentAttributes::ValueString).eq("red"));
        let statement = render(exists_on_projection(AttributeNameKey::from(7), value, &EntityRowRefs::unaliased(None)));
        assert_statement_snapshot!(
            "projection-probe-a-value-probe-places-its-condition-between-the-attribute-key-and-the-correlation",
            statement
        );
    }

    /// A walked probe carries an `OFFSET`, which keeps PostgreSQL from pulling
    /// it up into a semi-join.
    #[test]
    fn a_walked_probe_carries_an_offset() {
        let statement = render(probe(
            AttributeNameKey::from(7),
            Condition::all(),
            &EntityRowRefs::unaliased(None),
            ProbeShape::Walked,
        ));
        assert_statement_snapshot!("projection-probe-a-walked-probe-carries-an-offset", statement);
    }

    /// A shared probe tests expiry once and then each attribute key beside its
    /// own value, so every arm leads with the columns of its value index, and
    /// the arms bind in order before the correlation.
    #[test]
    fn a_shared_probe_pairs_each_attribute_key_with_its_own_value() {
        let test = |attribute: i32, value: &str| InstanceTest {
            attribute: AttributeNameKey::from(attribute),
            value: Condition::all().add(projection_column(CurrentAttributes::ValueUri).eq(value)),
        };
        assert_statement_snapshot!(
            "projection-probe-a-shared-probe-pairs-each-attribute-key-with-its-own-value",
            render(exists_any_on_projection(
                vec![test(7, "urn:a"), test(8, "urn:b")],
                &EntityRowRefs::unaliased(None),
                ProbeShape::Planned
            ))
        );
    }

    /// Clause 4.5.5: a probe held to datasets tests the grain key of the
    /// `datasetId` beside the attribute key, and one held to none tests the
    /// attribute key alone.
    #[test]
    fn a_probe_of_named_datasets_tests_the_grain_of_the_instance() {
        let (keys, rows) = ([AttributeNameKey::from(7), AttributeNameKey::from(8)], EntityRowRefs::unaliased(None));
        let named = DatasetFilter::DefaultOrNamed(vec!["urn:ngsi-ld:Dataset:a".parse().expect("a valid URI")]);
        assert_statement_snapshot!(
            "projection-probe-a-probe-of-named-datasets-tests-the-grain-of-the-instance-1",
            render(exists_among_on_projection(&keys, &named, &rows))
        );
        assert_statement_snapshot!(
            "projection-probe-a-probe-of-named-datasets-tests-the-grain-of-the-instance-2",
            render(exists_besides_on_projection(&keys, &named, &rows))
        );
        assert_statement_snapshot!(
            "projection-probe-a-probe-of-named-datasets-tests-the-grain-of-the-instance-3",
            render(exists_besides_on_projection(&keys, &DatasetFilter::Unfiltered, &rows))
        );
    }

    /// A keyed probe tests its value as one boolean test beside the attribute
    /// key and the correlation, so no value index can answer it.
    #[test]
    fn a_keyed_probe_tests_its_value_as_one_boolean_test() {
        let value = Condition::any()
            .add(projection_column(CurrentAttributes::ValueString).eq("red"))
            .add(projection_column(CurrentAttributes::ValueUri).eq("red"));
        let statement = render(probe(AttributeNameKey::from(7), value, &EntityRowRefs::unaliased(None), ProbeShape::Keyed));
        assert_statement_snapshot!("projection-probe-a-keyed-probe-tests-its-value-as-one-boolean-test", statement);
    }

    /// A keyed probe of presence alone has no value to wrap.
    #[test]
    fn a_keyed_presence_probe_is_the_planned_one() {
        let rows = EntityRowRefs::unaliased(None);
        assert_eq!(
            render(probe(AttributeNameKey::from(7), Condition::all(), &rows, ProbeShape::Keyed)).to_string(PostgresQueryBuilder),
            render(exists_on_projection(AttributeNameKey::from(7), Condition::all(), &rows)).to_string(PostgresQueryBuilder)
        );
    }

    /// A shared keyed probe wraps the disjunction of its arms whole.
    #[test]
    fn a_shared_keyed_probe_tests_its_arms_as_one_boolean_test() {
        let test = |attribute: i32, value: &str| InstanceTest {
            attribute: AttributeNameKey::from(attribute),
            value: Condition::all().add(projection_column(CurrentAttributes::ValueUri).eq(value)),
        };
        assert_statement_snapshot!(
            "projection-probe-a-shared-keyed-probe-tests-its-arms-as-one-boolean-test",
            render(exists_any_on_projection(
                vec![test(7, "urn:a"), test(8, "urn:b")],
                &EntityRowRefs::unaliased(None),
                ProbeShape::Keyed
            ))
        );
    }
}
