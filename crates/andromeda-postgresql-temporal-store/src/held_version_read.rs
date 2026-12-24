//! Finding the versions a branch holds of the instances other holders answered
//! (clause 4.5.5.3).
//!
//! The entities and Attributes looked for are the rows of one unnested array, each
//! with the identifiers looked for among its instances, so one statement answers a
//! page of entities. An Attribute is turned into its key there, so the history of
//! no other is probed for them. The history of each is read in a LATERAL that ends
//! in `OFFSET 0`, which keeps it a read of the entity's own streams: an index over
//! the identifiers of a stream answers it, whatever the length of the history. The
//! two columns an identifier is stored in are two such reads, as the index over
//! each answers one.

use crate::{
    entity_history_runs::entity_of,
    error::TemporalStoreError,
    history_branch::branch_of,
    history_row_decode::decode_attribute_name,
    history_row_identity::{decode_instance_identity, decode_write_identity, nullable_instant},
    repo::TemporalRepository,
    sought_rows::version_rows,
    stored_history_error::{HistoryColumn, HistoryTable},
};
use andromeda_ngsi_ld_lexicon::instance_identity::InstanceIdentity;
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_postgresql_query::history_source::{
    HistoryBranch,
    HistoryOf,
    axis::{axis_present, axis_window},
};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::{
    aggregate::array_agg_distinct,
    pg_array::any,
    pg_type::PostgresType,
    statement_planning::StatementPlanning,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_temporal_query::{
    alias::{Ah, An},
    entity_reads::READ_ENTITY_ID,
    selected_parts::holds_a_selected_part,
    settling_versions::settling_versions,
};
use andromeda_telemetry::statement::ObservedStatement;
use andromeda_temporal::{
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    local_versions::{HeldVersion, SoughtVersions},
    port::{
        held_version_reader::{HeldVersionReader, SettlingVersions},
        read_scope::TemporalReadScope,
    },
};
use async_trait::async_trait;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr, UnionType, Value};
use sqlx::postgres::PgRow;
use uuid::Uuid;

/// Alias `sought_uuid`: the instances looked for by an identifier of the form the
/// broker mints.
#[derive(Iden, Clone, Copy)]
#[iden = "sought_uuid"]
struct SoughtGenerated;

/// Alias `sought_text`: the instances looked for by any other identifier.
#[derive(Iden, Clone, Copy)]
#[iden = "sought_text"]
struct SoughtVerbatim;

/// Alias `sought`: the identifiers looked for of one Attribute of one entity.
#[derive(Iden, Clone, Copy)]
#[iden = "sought"]
struct Sought;

/// Alias `held`: the versions held of them.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// The columns of the instances looked for.
#[derive(Iden, Clone, Copy)]
enum SoughtColumn {
    /// The entity.
    #[iden = "entity_id"]
    EntityId,
    /// The expanded name of the Attribute.
    #[iden = "attribute_name"]
    AttributeName,
    /// The identifier of the instance.
    #[iden = "instance_id"]
    InstanceId,
    /// Every identifier of the Attribute of the entity.
    #[iden = "instance_ids"]
    InstanceIds,
}

/// The instances looked for by the identifiers one column holds.
struct SoughtInColumn<T> {
    /// The entity of each.
    entity_ids: Vec<String>,
    /// The Attribute of each.
    attribute_names: Vec<String>,
    /// The identifier of each.
    instance_ids: Vec<T>,
}

impl<T> SoughtInColumn<T> {
    /// None yet.
    const fn none() -> SoughtInColumn<T> {
        SoughtInColumn {
            entity_ids: Vec::new(),
            attribute_names: Vec::new(),
            instance_ids: Vec::new(),
        }
    }

    /// Add the instance `instance_id` of an Attribute `of` names.
    fn push(&mut self, of: &SoughtVersions, instance_id: T) {
        self.entity_ids.push(of.entity_id.to_string());
        self.attribute_names.push(of.attribute_name.to_string());
        self.instance_ids.push(instance_id);
    }
}

/// The array columns the instances looked for are unnested from, their identifiers
/// an array of `identifiers`.
fn sought_columns(identifiers: PostgresType) -> [UnnestColumn; 3] {
    [
        UnnestColumn::new(SoughtColumn::EntityId, PostgresType::TextArray),
        UnnestColumn::new(SoughtColumn::AttributeName, PostgresType::TextArray),
        UnnestColumn::new(SoughtColumn::InstanceId, identifiers),
    ]
}

/// The versions `branch` holds inside `window` and `kept` admits of the instances
/// `sought` names by what `column` holds, their arrays unnested under `alias` into
/// `columns`.
fn versions_by<T>(
    branch: &HistoryBranch,
    (window, kept): (TemporalWindow, Option<Condition>),
    sought: SoughtInColumn<T>,
    (column, alias, columns): (AttributeHistory, impl Iden + Copy + 'static, &[UnnestColumn; 3]),
) -> SelectStatement
where
    Value: From<Vec<T>>,
{
    let [entity_id, attribute_name, instance_id] = columns;
    let by_attribute = Query::select()
        .column((alias, SoughtColumn::EntityId))
        .column((An, AttributeNames::AttributeNameKey))
        .expr_as(array_agg_distinct(Expr::col((alias, SoughtColumn::InstanceId))), SoughtColumn::InstanceIds)
        .from_function(
            unnest_call([
                (entity_id, Expr::val(sought.entity_ids)),
                (attribute_name, Expr::val(sought.attribute_names)),
                (instance_id, Expr::val(sought.instance_ids)),
            ]),
            alias,
        )
        .join_as(
            JoinType::Join,
            AttributeNames::Table,
            An,
            Expr::col((An, AttributeNames::Name)).equals((alias, SoughtColumn::AttributeName)),
        )
        .group_by_col((alias, SoughtColumn::EntityId))
        .group_by_col((An, AttributeNames::AttributeNameKey))
        .take();
    let condition = Condition::all()
        .add(Expr::col((Ah, HistoryGrain::AttributeNameKey)).equals((Sought, AttributeNames::AttributeNameKey)))
        .add(Expr::col((Ah, column)).eq(any(Expr::col((Sought, SoughtColumn::InstanceIds)))))
        .add(axis_present(Ah, window.timeproperty))
        .add(axis_window(Ah, window.timeproperty, &window.interval))
        .add_option(kept);
    let mut held = version_rows(branch, &sought_entity(), condition);
    held.offset(0);
    Query::select()
        .expr_as(Expr::col((Sought, SoughtColumn::EntityId)), Alias::new(READ_ENTITY_ID))
        .column((Held, Asterisk))
        .from_subquery(by_attribute, Sought)
        .join_lateral(JoinType::Join, held, Held, SimpleExpr::from(true))
        .take()
}

/// The entity one row of [`Sought`] looks for the versions of.
fn sought_entity_id() -> SimpleExpr {
    Expr::col((Sought, SoughtColumn::EntityId))
}

/// Its history.
fn sought_entity() -> HistoryOf {
    HistoryOf::Entity(sought_entity_id())
}

/// The versions `branch` holds inside `window` of the instances `sought` names, the
/// ones `kept` admits under [`Ah`] of the entity [`sought_entity`] names; `None` when
/// it names none.
fn versions_held(
    branch: &HistoryBranch,
    window: TemporalWindow,
    kept: Option<&Condition>,
    sought: &[SoughtVersions],
) -> Option<UnnestAliased<SelectStatement>> {
    let mut generated: SoughtInColumn<Uuid> = SoughtInColumn::none();
    let mut verbatim: SoughtInColumn<String> = SoughtInColumn::none();
    for versions in sought {
        for identity in &versions.identities {
            match identity {
                InstanceIdentity::Generated(uuid) => generated.push(versions, *uuid),
                InstanceIdentity::Verbatim(identifier) => verbatim.push(versions, identifier.to_string()),
            }
        }
    }
    let (uuids, texts) = (sought_columns(PostgresType::UuidArray), sought_columns(PostgresType::TextArray));
    let by_uuid = (!generated.instance_ids.is_empty()).then(|| {
        versions_by(
            branch,
            (window, kept.cloned()),
            generated,
            (AttributeHistory::GeneratedInstanceId, SoughtGenerated, &uuids),
        )
    });
    let by_text = (!verbatim.instance_ids.is_empty()).then(|| {
        versions_by(
            branch,
            (window, kept.cloned()),
            verbatim,
            (AttributeHistory::VerbatimInstanceId, SoughtVerbatim, &texts),
        )
    });
    let statement = by_uuid
        .into_iter()
        .chain(by_text)
        .reduce(|mut read, next| read.union(UnionType::All, next).take())?;
    Some(
        UnnestAliased::new(statement)
            .with_columns(SoughtGenerated, &uuids)
            .with_columns(SoughtVerbatim, &texts),
    )
}

/// The version one row of [`versions_held`] holds.
fn decode_version(row: &PgRow) -> Result<HeldVersion, TemporalError> {
    let recency = (
        nullable_instant(row, HistoryColumn::ObservedAt)?,
        nullable_instant(row, HistoryColumn::ModifiedAt)?,
    );
    HeldVersion::new(
        (entity_of(row)?, decode_attribute_name(row)?),
        decode_instance_identity(row, HistoryTable::AttributeHistory)?,
        recency,
        decode_write_identity(row, HistoryTable::AttributeHistory)?,
    )
}

/// The rows of the attribute history `observations` names, each as its `write_id`
/// and its `write_ordinal`; `None` when it names none.
///
/// # Errors
///
/// Returns [`TemporalStoreError::WriteOrdinal`] when no row can have the place an
/// observation has in its write.
pub(crate) fn rows_named(observations: &[TemporalObservationIdentity]) -> Result<Option<SelectStatement>, TemporalStoreError> {
    if observations.is_empty() {
        return Ok(None);
    }
    let write_ids: Vec<Uuid> = observations.iter().map(|observation| observation.write_id.as_uuid()).collect();
    let ordinals = observations
        .iter()
        .map(|observation| observation.ordinal.as_i32())
        .collect::<Result<Vec<i32>, _>>()?;
    let columns = [
        UnnestColumn::new(AttributeHistory::WriteId, PostgresType::UuidArray),
        UnnestColumn::new(AttributeHistory::WriteOrdinal, PostgresType::IntegerArray),
    ];
    let [write_id, write_ordinal] = &columns;
    let named = unnest_call([(write_id, Expr::val(write_ids)), (write_ordinal, Expr::val(ordinals))]);
    Ok(Some(Query::select().column(Asterisk).from_function(named, Alias::new("replaced")).take()))
}

#[async_trait]
impl HeldVersionReader for TemporalRepository {
    async fn held_versions(
        &self,
        scope: &TemporalReadScope<'_>,
        settling: SettlingVersions<'_>,
        sought: Vec<SoughtVersions>,
    ) -> Result<Vec<HeldVersion>, TemporalError> {
        let branch = branch_of(scope);
        let (window, kept) = match settling {
            SettlingVersions::InWindow(window) => (window, None),
            SettlingVersions::OfSelectedParts(compiled) => {
                let names = self.resolve_query_names(compiled).await?;
                let selected = holds_a_selected_part(&branch, sought_entity_id(), compiled, &names.types);
                (compiled.window, selected.map(|selected| Condition::all().add(selected)))
            }
            SettlingVersions::KeptHere(compiled) => {
                let names = self.resolve_query_names(compiled).await?;
                let kept = settling_versions(&branch, &sought_entity(), compiled, &names).map_err(TemporalStoreError::Render)?;
                (compiled.window, kept)
            }
        };
        let Some(statement) = versions_held(&branch, window, kept.as_ref(), &sought) else {
            return Ok(Vec::new());
        };
        let rows = self
            .execute_temporal_query(ObservedStatement::TemporalHistory, &statement, StatementPlanning::Cached)
            .await?;
        rows.iter().map(decode_version).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::held_version_read::{rows_named, sought_entity, sought_entity_id, versions_held};
    use andromeda_context_commit::{write_id::WriteId, write_ordinal::WriteOrdinal};
    use andromeda_ngsi_ld_lexicon::{instance_identity::InstanceIdentity, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
        type_selection::TypeSelection,
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use andromeda_postgresql_temporal_query::{selected_parts::holds_a_selected_part, settling_versions::settling_versions};
    use andromeda_temporal::{append_intent::TemporalObservationIdentity, local_versions::SoughtVersions};
    use iri_rs::IriBuf;
    use sea_query::Condition;
    use uuid::Uuid;

    /// The instances `identities` of the `speed` of a vehicle.
    fn sought(identities: Vec<InstanceIdentity>) -> SoughtVersions {
        SoughtVersions {
            entity_id: "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
            attribute_name: "https://example.com/speed".parse().expect("an attribute name"),
            identities,
        }
    }

    fn window(timeproperty: TimeProp) -> TemporalWindow {
        TemporalWindow::builder()
            .timeproperty(timeproperty)
            .interval(TimeInterval::After("2030-01-01T12:00:00Z".parse().expect("an instant")))
            .build()
    }

    /// An instance whose identifier a client wrote.
    fn verbatim() -> InstanceIdentity {
        InstanceIdentity::from_identifier("urn:i:x".parse().expect("an identifier"))
    }

    /// A query for the entities with a `speed` past 50, of the datasets `named`.
    fn fast(named: Vec<DatasetSelector>) -> CompiledTemporalQuery {
        let filter = EXAMPLE_NAMESPACE
            .expanded("speed>50".parse::<Filter<Written>>().expect("q parses"))
            .expect("the names expand");
        CompiledTemporalQuery::builder()
            .entities(
                EntitySelection::builder()
                    .q(Some(CompiledFilter::new(filter, LanguageMatching::TagEquality)))
                    .build(),
            )
            .window(window(TimeProp::Observed))
            .instances(InstanceSelection::builder().dataset_id_filter(named).build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::Normalized)
                    .aggr_methods(Vec::new())
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    /// Each column an identifier is stored in is a read of its own, inside the
    /// window, of every dataset.
    #[test]
    fn the_versions_of_a_page_are_read_in_one_statement() {
        let generated = InstanceIdentity::Generated(Uuid::from_u128(7));
        let recorded = versions_held(
            &HistoryBranch::live_recorded(),
            window(TimeProp::Observed),
            None,
            &[sought(vec![generated.clone(), verbatim()])],
        );
        assert_statement_snapshot!(
            "held-version-read-the-versions-of-a-page-are-read-in-one-statement",
            recorded.expect("two instances to look for")
        );
        let queued = versions_held(&HistoryBranch::live(), window(TimeProp::Modified), None, &[sought(vec![generated])]);
        assert_statement_snapshot!("held-version-read-a-queued-version-is-one-held", queued.expect("an instance to look for"));
        assert!(versions_held(&HistoryBranch::live(), window(TimeProp::Observed), None, &[sought(Vec::new())]).is_none());
    }

    /// Clause 5.7.4.4 puts an Entity together from the local Entities whose types
    /// match, so a version held of one of another type settles none.
    #[test]
    fn a_version_of_a_part_of_another_type_is_none_held() {
        let mut compiled = fast(Vec::new());
        let vehicle = TypeSelection::single(IriBuf::new("https://example.com/Vehicle").expect("an IRI").into());
        compiled.entities.selectors = vec![EntityConstraint::builder().type_selection(Some(vehicle)).build()];
        let types = ResolvedNames::from_pairs([("https://example.com/Vehicle".parse().expect("a type name"), EntityTypeNameKey::from(3))]);
        let branch = HistoryBranch::live_recorded();
        let selected = holds_a_selected_part(&branch, sought_entity_id(), &compiled, &types).map(|selected| Condition::all().add(selected));
        let read = versions_held(&branch, compiled.window, selected.as_ref(), &[sought(vec![verbatim()])]);
        assert_statement_snapshot!(
            "held-version-read-a-version-of-a-part-of-another-type-is-none-held",
            read.expect("an instance to look for")
        );
    }

    /// The filters are read over the entity each instance looked for is of, and over
    /// none of a dataset the query does not name.
    #[test]
    fn a_version_the_filters_leave_out_is_none_held() {
        let branch = HistoryBranch::live_recorded();
        let compiled = fast(vec!["urn:ngsi-ld:Dataset:a".parse().expect("a dataset selector")]);
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs([("https://example.com/speed".parse().expect("an attribute name"), AttributeNameKey::from(7))]),
            ..QueryNames::default()
        };
        let kept = settling_versions(&branch, &sought_entity(), &compiled, &names).expect("renders");
        let read = versions_held(&branch, window(TimeProp::Observed), kept.as_ref(), &[sought(vec![verbatim()])]);
        assert_statement_snapshot!(
            "held-version-read-a-version-the-filters-leave-out-is-none-held",
            read.expect("an instance to look for")
        );
    }

    #[test]
    fn a_replaced_row_is_named_by_its_write() {
        let observation = |write, position| TemporalObservationIdentity {
            write_id: WriteId::from_uuid(Uuid::from_u128(write)),
            ordinal: WriteOrdinal::at(position),
        };
        let named = rows_named(&[observation(1, 0), observation(2, 5)]).expect("two places in a write");
        assert_statement_snapshot!("held-version-read-a-replaced-row-is-named-by-its-write", named.expect("two rows"));
        assert!(rows_named(&[]).expect("no place to state").is_none());
        assert!(rows_named(&[observation(1, u32::MAX)]).is_err());
    }
}
