//! Reading an Entity's `current_attributes` rows back.
//!
//! Rows are read without an `ORDER BY`: assembly puts them in written order by
//! their ordinal, which costs less than sorting wide rows in the statement. A
//! row's string and URI each read as one column, whichever side of the length
//! split holds them.
//!
//! A statement selects a row's columns in the order of [`RowColumn`], and the
//! reader reads them by position in that order: the names and types are
//! checked once per result, not once per row and column.
//!
//! A read whose result no reader takes the instances' own system times from
//! selects a typed null in place of each and never decodes those two cells,
//! while a stored null under a read that takes them is still a store fault.

use crate::{
    current_attribute::{
        read::row_columns::{RowColumn, RowKey, select_row_columns},
        row::{CurrentAttributeRow, RowSystemTimes},
    },
    entity::stored_entity_error::StoredEntityError,
    error::ContextStoreError,
    result_columns::ContractCells,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes};
use andromeda_postgresql_attribute_instance::{
    stored_members::{InstanceMembers, MemberColumns, StoredInstanceError},
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::{
    pg_array::{is_any_of, is_none_of},
    statement_arguments::StatementArguments,
    supplied_membership::{SuppliedMembership, is_member_of, is_not_member_of},
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, dataset_key::DatasetKey, entity_key::EntityKey, resolved_names::ResolvedNames};
use iri_rs::IriBuf;
use sea_query::{Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr};

/// The columns a row is selected and read as, in order.
pub mod row_columns;

/// The name a statement reads rows under, `ca`.
#[derive(Iden, Clone, Copy)]
#[iden = "ca"]
pub struct Rows;

/// The rows of an Entity a read takes, by attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowSelection {
    /// Every row.
    Every,
    /// The rows of these attributes; none when the list is empty.
    Named(Vec<AttributeNameKey>),
    /// The rows of every attribute but these.
    AllBut(Vec<AttributeNameKey>),
}

impl RowSelection {
    /// The rows holding the Attributes `returned` lets a response hold, by
    /// the keys `attributes` resolved. A name with no key is held by no row:
    /// it takes nothing when named and sets nothing apart when excluded.
    #[must_use]
    pub fn of(returned: &ReturnedAttributes<'_>, attributes: &ResolvedNames<AttributeName>) -> RowSelection {
        let keys = |iris: &[&IriBuf]| iris.iter().filter_map(|iri| attributes.get_str(iri.as_str())).collect();
        match returned {
            ReturnedAttributes::Every => RowSelection::Every,
            ReturnedAttributes::Named(iris) => RowSelection::Named(keys(iris)),
            ReturnedAttributes::AllBut(iris) => RowSelection::AllBut(keys(iris)),
        }
    }

    /// Whether the selection takes no row at all.
    #[must_use]
    pub const fn takes_none(&self) -> bool {
        match self {
            RowSelection::Named(keys) => keys.is_empty(),
            RowSelection::Every | RowSelection::AllBut(_) => false,
        }
    }

    /// The condition on `ca.attribute_name_key` the selection reads rows by,
    /// `None` when it takes every row.
    #[must_use]
    pub fn condition(&self) -> Option<SimpleExpr> {
        let key = || Expr::col((Rows, CurrentAttributes::AttributeNameKey));
        let bound = |keys: &[AttributeNameKey]| keys.iter().map(|key| key.get()).collect::<Vec<i32>>();
        match self {
            RowSelection::Every => None,
            RowSelection::AllBut(keys) if keys.is_empty() => None,
            RowSelection::Named(keys) => Some(is_any_of(key(), bound(keys))),
            RowSelection::AllBut(keys) => Some(is_none_of(key(), bound(keys))),
        }
    }
}

impl RowSelection {
    /// Supply the attribute keys of the selection to a run, returning what
    /// stands for it in a statement rendered once per shape.
    #[must_use]
    pub fn supplied(&self, arguments: &mut StatementArguments<'_>) -> SuppliedSelection {
        let bound = |keys: &[AttributeNameKey]| keys.iter().map(|key| key.get()).collect::<Vec<i32>>();
        match self {
            RowSelection::Every => SuppliedSelection::Every,
            RowSelection::Named(keys) => SuppliedSelection::Named(arguments.membership(bound(keys))),
            RowSelection::AllBut(keys) => SuppliedSelection::AllBut(arguments.membership(bound(keys))),
        }
    }
}

/// A [`RowSelection`] whose attribute keys a run is supplied: part of the
/// shape of a statement reading the rows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SuppliedSelection {
    /// Every row.
    Every,
    /// The rows of these attributes; none when the list is empty.
    Named(SuppliedMembership),
    /// The rows of every attribute but these.
    AllBut(SuppliedMembership),
}

impl SuppliedSelection {
    /// The condition on the row read under [`Rows`] the selection makes,
    /// `None` when it takes every row, as [`RowSelection::condition`] spells
    /// it.
    #[must_use]
    pub fn condition(self) -> Option<SimpleExpr> {
        let key = || Expr::col((Rows, CurrentAttributes::AttributeNameKey));
        match self {
            SuppliedSelection::Every | SuppliedSelection::AllBut(SuppliedMembership::Empty) => None,
            SuppliedSelection::Named(keys) => Some(is_member_of(key(), keys)),
            SuppliedSelection::AllBut(keys) => Some(is_not_member_of(key(), keys)),
        }
    }
}

/// The rows of one Entity a statement reads in a subquery lateral to it
/// ([`RowStatement::of_lateral`]).
#[derive(Debug)]
pub struct LateralRows<'a> {
    /// The Entity's key, as the statement around the subquery reads it.
    pub entity_key: SimpleExpr,
    /// The rows of the Entity the read takes.
    pub selection: &'a RowSelection,
    /// The condition on the statement around the subquery under which the
    /// subquery reads any row.
    pub read_while: SimpleExpr,
}

/// A statement that selects `current_attributes` rows, beside the choice it
/// selects each row instance's own system times by, which its result is read
/// back by.
#[derive(Debug)]
pub struct RowStatement {
    /// The statement.
    select: SelectStatement,
    /// How the statement selects each row instance's own system times.
    instance_times: InstanceSystemTimes,
}

impl RowStatement {
    /// `select` with a row's columns, read from [`Rows`], after the columns it
    /// selects already, the instance's own system times selected as
    /// `instance_times` asks.
    #[must_use]
    pub fn new(mut select: SelectStatement, instance_times: InstanceSystemTimes) -> RowStatement {
        select_row_columns(&mut select, instance_times);
        RowStatement { select, instance_times }
    }

    /// `select` left-joined to the rows `lateral` reads, in the branch
    /// `target` names, each row's columns selected whole from the lateral
    /// subquery after the columns `select` selects already, the instance's own
    /// system times selected as `instance_times` asks:
    ///
    /// ```sql
    /// SELECT <select's columns>, ca.* FROM <select's relations>
    /// LEFT JOIN LATERAL (
    ///   SELECT <row columns> FROM current_attributes ca
    ///   WHERE ca.entity_key = <entity key> [AND <selection>] AND <read while>
    ///   OFFSET 0
    /// ) AS ca ON TRUE
    /// ```
    ///
    /// The `OFFSET 0` keeps PostgreSQL from pulling the subquery up into a
    /// join, whose filter would read the rows of a head the condition refuses
    /// and drop them only then; behind it the condition is a one-time filter
    /// of each head's rows read, and a head it refuses reads none.
    #[must_use]
    pub fn of_lateral(mut select: SelectStatement, target: &ContextTarget, lateral: LateralRows<'_>, instance_times: InstanceSystemTimes) -> RowStatement {
        let LateralRows {
            entity_key,
            selection,
            read_while,
        } = lateral;
        let mut rows = Query::select();
        select_row_columns(&mut rows, instance_times);
        rows.from_as(table_of(target, CurrentAttributes::Table), Rows)
            .and_where(Expr::col((Rows, CurrentAttributes::EntityKey)).eq(entity_key));
        if let Some(condition) = selection.condition() {
            rows.and_where(condition);
        }
        rows.and_where(read_while).offset(0);
        select
            .column((Rows, Asterisk))
            .join_lateral(JoinType::LeftJoin, rows.take(), Rows, Condition::all());
        RowStatement { select, instance_times }
    }

    /// The statement.
    #[must_use]
    pub const fn select(&self) -> &SelectStatement {
        &self.select
    }

    /// The statement, taken by value.
    #[must_use]
    pub fn into_select(self) -> SelectStatement {
        self.select
    }

    /// How the statement selects each row instance's own system times.
    #[must_use]
    pub const fn instance_times(&self) -> InstanceSystemTimes {
        self.instance_times
    }
}

/// The rows of the Entities `keys` names that `selection` takes, each with its
/// Entity's key, the instance's own system times selected as `instance_times`
/// asks:
///
/// ```sql
/// SELECT ca.entity_key, <row columns> FROM current_attributes ca
/// WHERE ca.entity_key = ANY($1) [AND ca.attribute_name_key = ANY($2) | <> ALL($2)]
/// ```
#[must_use]
pub fn rows_of(target: &ContextTarget, keys: &[EntityKey], selection: &RowSelection, instance_times: InstanceSystemTimes) -> RowStatement {
    let mut select = Query::select();
    select
        .column((Rows, RowKey::EntityKey.column()))
        .from_as(table_of(target, CurrentAttributes::Table), Rows)
        .and_where(is_any_of(Expr::col((Rows, CurrentAttributes::EntityKey)), keys.iter().map(|key| key.get())));
    if let Some(condition) = selection.condition() {
        select.and_where(condition);
    }
    RowStatement::new(select, instance_times)
}

/// One row's columns, as [`select_row_columns`] selects them.
#[derive(Debug)]
pub struct CurrentAttributeRecord<'r> {
    /// `ordinal`.
    pub ordinal: i32,
    /// `created_at` and `modified_at`, `None` when the read left them unread.
    pub system_times: Option<RowSystemTimes>,
    /// `sub_attributes`, null when the instance has none.
    pub sub_attributes: Option<Vec<SubAttributeRecord>>,
    /// `dataset_key`, the grain key of the instance's `datasetId`.
    pub dataset_key: &'r str,
    /// The other members.
    pub members: MemberColumns,
}

impl TryFrom<CurrentAttributeRecord<'_>> for CurrentAttributeRow<Option<RowSystemTimes>> {
    type Error = StoredInstanceError;

    fn try_from(record: CurrentAttributeRecord<'_>) -> Result<CurrentAttributeRow<Option<RowSystemTimes>>, StoredInstanceError> {
        Ok(CurrentAttributeRow {
            ordinal: record.ordinal,
            members: InstanceMembers::read(DatasetKey::stored(record.dataset_key).dataset_id()?, record.members)?,
            system_times: record.system_times,
            sub_attributes: record
                .sub_attributes
                .unwrap_or_default()
                .into_iter()
                .map(SubAttributeElement::try_from)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The row `cells` hold, or `None` for the nulls a left join gives an Entity
/// without rows: `ordinal` is never null on a stored row. The instance's own
/// system times are read as `instance_times` asks, the statement having
/// selected them the same way.
///
/// # Errors
///
/// Returns [`ContextStoreError`] when a column does not decode, or when the
/// row or one of its elements breaks its invariants.
pub fn row_of(
    cells: &ContractCells<'_, RowColumn>,
    instance_times: InstanceSystemTimes,
) -> Result<Option<CurrentAttributeRow<Option<RowSystemTimes>>>, ContextStoreError> {
    let Some(ordinal) = cells.ordinal()? else {
        return Ok(None);
    };
    let record = CurrentAttributeRecord {
        ordinal,
        system_times: system_times(cells, instance_times)?,
        sub_attributes: cells.sub_attributes()?,
        dataset_key: cells.dataset_key()?,
        members: member_columns(cells)?,
    };
    Ok(Some(
        CurrentAttributeRow::try_from(record).map_err(|error| StoredEntityError::Row(Box::new(error)))?,
    ))
}

/// The instance's own system times `cells` hold, `None` without a decode when
/// `instance_times` let the statement select nulls in their place.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when a column does not decode, a stored null
/// among them.
fn system_times(cells: &ContractCells<'_, RowColumn>, instance_times: InstanceSystemTimes) -> Result<Option<RowSystemTimes>, sqlx::Error> {
    match instance_times {
        InstanceSystemTimes::Needed => Ok(Some(RowSystemTimes {
            created_at: cells.created_at()?,
            modified_at: cells.modified_at()?,
        })),
        InstanceSystemTimes::Unneeded => Ok(None),
    }
}

/// The member columns `cells` hold.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when a column does not decode.
fn member_columns(cells: &ContractCells<'_, RowColumn>) -> Result<MemberColumns, sqlx::Error> {
    Ok(MemberColumns {
        attribute_name_key: cells.attribute_name_key()?,
        attribute_kind: cells.attribute_kind()?,
        value_kind: cells.value_kind()?,
        value_number: cells.value_number()?,
        value_string: cells.value_string()?,
        value_boolean: cells.value_boolean()?,
        value_date_time: cells.value_date_time()?,
        value_geometry: cells.value_geometry()?,
        value_geometry_members: cells.value_geometry_members()?,
        value_object: cells.value_object()?,
        value_uri: cells.value_uri()?,
        value_datatype_key: cells.value_datatype_key()?,
        value_language: cells.value_language()?,
        value_type_key: cells.value_type_key()?,
        object_type_keys: cells.object_type_keys()?,
        unit_code_id: cells.unit_code_id()?,
        observed_at: cells.observed_at()?,
        expires_at: cells.expires_at()?,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::{
            assemble::assemble,
            flatten::flatten,
            read::{
                CurrentAttributeRecord,
                RowSelection,
                row_columns::{RowColumn, RowKey},
                rows_of,
            },
            round_trip_tests::{committed, dictionary, document, every_family, family, nested_every_family, ngsi, read_with_times},
            row::{CurrentAttributeRow, RowSystemTimes},
        },
        result_columns::{
            contract_start,
            fixtures::{contract_names, selected_columns, selected_names},
        },
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_query::projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes};
    use andromeda_postgresql_attribute_instance::{
        stored_members::{MemberColumns, StoredInstanceError},
        sub_attribute::{EwkbGeometry, SubAttributeRecord},
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{
        attribute_name_key::AttributeNameKey,
        dataset_key::DatasetKey,
        entity_key::EntityKey,
        resolved_names::ResolvedNames,
        value_kind::ValueKind,
    };
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;
    use sonic_rs::json;

    /// The statement selects the columns the reader reads, in the order it
    /// reads them, each of a type the reader decodes it as, whether it reads
    /// the instances' own system times or selects typed nulls in their place.
    #[test]
    fn the_rows_of_a_page_select_the_key_then_the_row_contract() {
        for instance_times in [InstanceSystemTimes::Needed, InstanceSystemTimes::Unneeded] {
            let sql = rows_of(&ContextTarget::Live, &keys(), &RowSelection::Every, instance_times)
                .select()
                .to_string(PostgresQueryBuilder);
            assert_eq!(
                selected_names(&sql),
                contract_names::<RowKey>().chain(contract_names::<RowColumn>()).collect::<Vec<_>>()
            );
            let columns = selected_columns(&sql);
            assert_eq!(contract_start::<RowKey, _>(&columns), Ok(0));
            assert_eq!(contract_start::<RowColumn, _>(&columns), Ok(1));
        }
    }

    /// The record the reader fills from the cells of `row`, its instance's
    /// system times read as `system_times`, its dataset key written into
    /// `dataset_key`.
    fn record_of(row: CurrentAttributeRow<RowSystemTimes>, system_times: Option<RowSystemTimes>, dataset_key: &mut String) -> CurrentAttributeRecord<'_> {
        let CurrentAttributeRow {
            ordinal,
            members,
            system_times: _,
            sub_attributes,
        } = row;
        let (dataset_id, columns) = members.into_columns().expect("a row's members");
        DatasetKey::of(dataset_id.as_ref()).as_str().clone_into(dataset_key);
        CurrentAttributeRecord {
            ordinal,
            system_times,
            sub_attributes: (!sub_attributes.is_empty()).then(|| {
                sub_attributes
                    .into_iter()
                    .map(|element| SubAttributeRecord::try_from(element).expect("the element encodes"))
                    .collect()
            }),
            dataset_key,
            members: columns,
        }
    }

    /// The record the reader fills from a row's cells converts back to the
    /// row, for every family with its sub-attribute elements through their
    /// composite, a `LanguageProperty`, a `JsonProperty`, a structured value, a
    /// seal, a named dataset and the members a row leaves null.
    #[test]
    fn the_record_of_every_row_converts_back_to_the_row() {
        let state = committed(&document(&every_family(&nested_every_family())));
        let (keys, _) = dictionary(&state);
        let rows = flatten(state.attributes(), &keys).expect("the state flattens");
        let expected = flatten(state.attributes(), &keys).expect("the state flattens");
        assert_eq!(rows.len(), 8);
        for (row, expected) in rows.into_iter().zip(expected) {
            let times = Some(row.system_times);
            let mut dataset_key = String::new();
            let record = record_of(row, times, &mut dataset_key);
            assert_eq!(
                CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record).expect("the record converts"),
                read_with_times(expected)
            );
        }
    }

    /// A record read without its instance's system times converts to the row
    /// that holds none, every other member as stored.
    #[test]
    fn a_record_read_without_system_times_converts_to_a_row_without_them() {
        let state = committed(&document(&every_family(&nested_every_family())));
        let (keys, _) = dictionary(&state);
        let rows = flatten(state.attributes(), &keys).expect("the state flattens");
        let expected = flatten(state.attributes(), &keys).expect("the state flattens");
        for (row, expected) in rows.into_iter().zip(expected) {
            let mut dataset_key = String::new();
            let record = record_of(row, None, &mut dataset_key);
            let converted = CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record).expect("the record converts");
            assert_eq!(converted.system_times, None);
            assert_eq!(
                converted,
                CurrentAttributeRow {
                    system_times: None,
                    ..read_with_times(expected)
                }
            );
        }
    }

    #[test]
    fn a_record_whose_dataset_key_is_no_identifier_is_refused() {
        let state = committed(&document(&every_family(&sonic_rs::json!({}))));
        let (keys, _) = dictionary(&state);
        let row = flatten(state.attributes(), &keys).expect("the state flattens").remove(0);
        let times = Some(row.system_times);
        let mut dataset_key = String::new();
        let record = CurrentAttributeRecord {
            dataset_key: "not an identifier",
            ..record_of(row, times, &mut dataset_key)
        };
        assert!(matches!(
            CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record),
            Err(StoredInstanceError::DatasetId(_))
        ));
    }

    /// An Entity whose default `location` is written as a JSON string (clause
    /// 4.7.2), so its hoisted row is of the String kind.
    fn located_by_text() -> EntityState {
        let text = r#"{"type": "Point", "coordinates": [1.5, 2.5]}"#;
        committed(&document(&json!({
            ngsi("location"): [{"@type": family("GeoProperty"), ngsi("hasValue"): [{"@value": text}]}]
        })))
    }

    /// The hoisted row of a `location` written as a string reads back from
    /// the cells the statement selects for it, its text and no geometry, and
    /// assembles into the state written.
    #[test]
    fn a_hoisted_location_written_as_a_string_reads_back_from_its_text() {
        let state = located_by_text();
        let (keys, names) = dictionary(&state);
        let read: Vec<_> = flatten(state.attributes(), &keys)
            .expect("the state flattens")
            .into_iter()
            .map(|row| {
                let times = Some(row.system_times);
                let mut dataset_key = String::new();
                CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record_of(row, times, &mut dataset_key)).expect("the record converts")
            })
            .collect();
        assert_eq!(&assemble(read, &names).expect("the rows assemble"), state.attributes());
    }

    /// The geometry the string parses into, read beside the string, is
    /// refused: the hoisted row of the String kind holds no geometry, the
    /// parsed one being its location row's alone.
    #[test]
    fn a_hoisted_location_string_read_beside_its_parsed_geometry_is_refused() {
        let state = located_by_text();
        let (keys, _) = dictionary(&state);
        let row = flatten(state.attributes(), &keys).expect("the state flattens").remove(0);
        let parsed = EwkbGeometry::of(state.location_geometry().expect("the string parses into a geometry")).expect("the geometry encodes");
        let times = Some(row.system_times);
        let mut dataset_key = String::new();
        let record = record_of(row, times, &mut dataset_key);
        let record = CurrentAttributeRecord {
            members: MemberColumns {
                value_geometry: Some(parsed),
                ..record.members
            },
            ..record
        };
        assert!(matches!(
            CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record),
            Err(StoredInstanceError::ValueFields { kind: ValueKind::String })
        ));
    }

    fn keys() -> Vec<EntityKey> {
        [3_i64, 1, 2]
            .into_iter()
            .map(|key| EntityKey::try_from(key).expect("a surrogate key"))
            .collect()
    }

    fn names(keys: &[i32]) -> Vec<AttributeNameKey> {
        keys.iter().copied().map(AttributeNameKey::from).collect()
    }

    /// The page's order is restored by assembly, so the rows of a page are
    /// read by one membership test on the grain index's leading column and
    /// never sorted. The length split is invisible to a read: a row's string
    /// and its URI each read as one column, whichever column holds them.
    #[test]
    fn a_page_reads_its_rows_by_entity_key_unsorted_with_their_system_times() {
        assert_statement_snapshot!(
            "current-attribute-read-a-page-reads-its-rows-by-entity-key-unsorted-with-their-system-times",
            rows_of(&ContextTarget::Live, &keys(), &RowSelection::Every, InstanceSystemTimes::Needed)
                .select()
                .clone()
        );
    }

    /// Clause 6.3.11: a page whose response writes no system time selects a
    /// typed null under the name of each of the instance's own times, so the
    /// result keeps the columns the reader checks.
    #[test]
    fn a_page_without_system_times_selects_a_typed_null_in_place_of_each() {
        assert_statement_snapshot!(
            "current-attribute-read-a-page-without-system-times-selects-a-typed-null-in-place-of-each",
            rows_of(&ContextTarget::Live, &keys(), &RowSelection::Every, InstanceSystemTimes::Unneeded)
                .select()
                .clone()
        );
    }

    /// Clause 4.21: `attrs=a,b` returns `a` and `b` alone, so only their rows
    /// are read.
    #[test]
    fn attrs_pushes_the_names_into_stage_two() {
        assert_statement_snapshot!(
            "current-attribute-read-attrs-pushes-the-names-into-stage-two",
            rows_of(&ContextTarget::Live, &keys(), &RowSelection::Named(names(&[4, 7])), InstanceSystemTimes::Needed)
                .select()
                .clone()
        );
    }

    /// Clause 4.21: `omit=a` returns every attribute but `a`.
    #[test]
    fn omit_pushes_the_exclusion_into_stage_two() {
        assert_statement_snapshot!(
            "current-attribute-read-omit-pushes-the-exclusion-into-stage-two",
            rows_of(&ContextTarget::Live, &keys(), &RowSelection::AllBut(names(&[4])), InstanceSystemTimes::Needed)
                .select()
                .clone()
        );
    }

    /// An omission naming no stored attribute leaves every row read.
    #[test]
    fn an_exclusion_of_nothing_reads_every_row() {
        assert_eq!(RowSelection::AllBut(Vec::new()).condition(), None);
        assert!(!RowSelection::AllBut(Vec::new()).takes_none());
        assert!(RowSelection::Named(Vec::new()).takes_none());
    }

    fn iri(name: &str) -> IriBuf {
        IriBuf::new(format!("https://example.com/{name}")).expect("valid IRI")
    }

    fn known() -> ResolvedNames<AttributeName> {
        ResolvedNames::from_pairs(
            [("a", 4), ("b", 7)]
                .into_iter()
                .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("a name"), AttributeNameKey::from(key))),
        )
    }

    #[test]
    fn named_attributes_take_the_rows_of_those_the_dictionary_holds() {
        let (a, b, never) = (iri("a"), iri("b"), iri("never-written"));
        assert_eq!(
            RowSelection::of(&ReturnedAttributes::Named(vec![&a, &b, &never]), &known()),
            RowSelection::Named(names(&[4, 7]))
        );
    }

    /// Clause 4.21: `pick=id,type` returns no attribute, so no row is read.
    #[test]
    fn no_named_attribute_takes_no_row() {
        assert!(RowSelection::of(&ReturnedAttributes::Named(Vec::new()), &known()).takes_none());
    }

    #[test]
    fn excluded_attributes_take_every_row_but_theirs() {
        let (a, never) = (iri("a"), iri("never-written"));
        assert_eq!(
            RowSelection::of(&ReturnedAttributes::AllBut(vec![&a, &never]), &known()),
            RowSelection::AllBut(names(&[4]))
        );
    }

    #[test]
    fn every_attribute_takes_every_row() {
        assert_eq!(RowSelection::of(&ReturnedAttributes::Every, &known()), RowSelection::Every);
    }

    #[test]
    fn a_branch_reads_its_rows_from_its_own_schema() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let target = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        assert_statement_snapshot!(
            "current-attribute-read-a-branch-reads-its-rows-from-its-own-schema",
            rows_of(&target, &keys(), &RowSelection::Every, InstanceSystemTimes::Needed).select().clone()
        );
    }
}
