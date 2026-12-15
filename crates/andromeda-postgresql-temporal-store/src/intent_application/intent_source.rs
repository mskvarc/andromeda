//! The intents an application reads, and their entries.
//!
//! Every statement of an application reads one source relation under `i`,
//! one row per intent with the columns of `temporal_append_intents`: the
//! claimed rows of the queue, or a commit's intents bound as one
//! `temporal_intent[]` beside the commit's write identity. Each entry is
//! unnested beside its 1-based position under `e`, and an intent whose
//! entries are read carries the key of the first intent of the source
//! stating types for its Entity, computed once for the whole source. A statement adds the
//! catalogue relations it needs as further `FROM` items joined in its
//! `WHERE`, or as a `JOIN LATERAL` whose body names them, because the
//! position comes from an `UNNEST` of the intent row, and a `JOIN ... ON`
//! after it could not name the intent. The two sources
//! differ in that one relation alone, so the drain and the commit record
//! history through the same statements.

use crate::{
    error::TemporalStoreError,
    intent_application::established_evolution::EstablishedEvolution,
    stored_catalog_error::StoredCatalogError,
    temporal_entry_record::TemporalIntentRecord,
};
use andromeda_context_commit::write_record::WriteRecord;
use andromeda_postgresql_schema::{current::Entities, queue::TemporalAppendIntents, temporal_intent::TemporalEntry};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    cast::cast,
    external_arguments::ExternalArguments,
    pg_array::{has_elements, is_any_of},
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
    statement::Statement,
    unnest::{Ordinality, unnest_of},
};
use andromeda_postgresql_stored_values::{temporal_entry_kind::TemporalEntryKind, temporal_intent_reach::TemporalIntentReach};
use sea_query::{Asterisk, CaseStatement, DynIden, Expr, ExprTrait, Func, Iden, IntoIden, Query, SelectStatement, SimpleExpr, WindowStatement};
use sqlx::PgConnection;
use std::collections::HashSet;

/// The source relation's alias, `i`.
#[derive(Iden, Clone, Copy)]
#[iden = "i"]
pub(crate) struct I;

/// The alias of one unnested entry, `e`.
#[derive(Iden, Clone, Copy)]
#[iden = "e"]
pub(crate) struct E;

/// The alias of the Entity [`intent_entity_key`] reads, `ie`.
#[derive(Iden, Clone, Copy)]
#[iden = "ie"]
struct IntentEntity;

/// The key of the first intent of the source stating types for the Entity of
/// an intent, `first_typed_intent`, a column of the relation
/// [`source_entries`] reads under `i`; NULL when no intent of the source
/// states types for it.
#[derive(Iden, Clone, Copy)]
#[iden = "first_typed_intent"]
pub(crate) struct FirstTypedIntent;

/// The columns the source relation carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IntentColumns {
    /// The columns of `temporal_append_intents` alone.
    Stored,
    /// Those and [`FirstTypedIntent`].
    WithFirstTypedIntent,
}

/// The alias of one bound intent inside the bound source, `input`.
#[derive(Iden, Clone, Copy)]
#[iden = "input"]
pub(crate) struct Input;

/// The intents one application records, as its statements read them.
#[derive(Debug)]
pub enum IntentSource<'a> {
    /// The claimed rows of `temporal_append_intents` named by their keys,
    /// beside the needs their entries meet.
    Queued {
        /// The claimed intents' keys.
        keys: &'a [i64],
        /// The needs some claimed intent meets, read from the rows by
        /// [`IntentSource::claimed`].
        reach: Vec<TemporalIntentReach>,
    },
    /// One commit's intents, recorded under the commit's write identity.
    Bound {
        /// The write identity and instant every intent shares.
        record: &'a WriteRecord,
        /// The intents, in commit order, which is the order their keys take.
        intents: &'a [TemporalIntentRecord],
        /// The Temporal Evolutions the commit's own creates and updates
        /// wrote beside the current state, exactly as these intents establish
        /// or extend them: each Entity's one intent states its types at the
        /// commit's instant. The application proposes none of them to its
        /// upsert, reads each from its identity row, and lands only the
        /// memberships its write left to it.
        established: &'a [EstablishedEvolution],
    },
}

/// What of the entries a statement reads, so a bound source binds no more:
/// the server decodes every value it is sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EntryReads {
    /// What identifies each entry: its kind, grain and instance identifiers.
    Identities,
    /// What identifies each entry, and its instant on each clause 4.11 time
    /// axis.
    IdentitiesAndInstants,
    /// Every field of every entry.
    Everything,
}

/// The needs the claimed rows `keys` names meet, one code a row, read from
/// their `entry_needs` and never their entries.
pub(crate) fn reach_statement(keys: &[i64]) -> SelectStatement {
    let mut statement = Query::select();
    statement
        .distinct()
        .expr(unnest_of(Expr::col(TemporalAppendIntents::EntryNeeds)))
        .from(TemporalAppendIntents::Table)
        .and_where(is_any_of(Expr::col(TemporalAppendIntents::IntentKey), keys.iter().copied()));
    statement
}

impl<'a> IntentSource<'a> {
    /// The queued intents `keys` names, which the caller holds claimed, with
    /// the needs their entries meet.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when the needs cannot be read,
    /// and [`TemporalStoreError::StoredCatalog`] when a stored code names no
    /// need.
    pub async fn claimed(connection: &mut PgConnection, keys: &'a [i64]) -> Result<IntentSource<'a>, TemporalStoreError> {
        let codes: Vec<i16> = reach_statement(keys).to_query_scalar().fetch_all(connection).await?;
        let reach = codes
            .into_iter()
            .map(TemporalIntentReach::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoredCatalogError::IntentReach)?;
        Ok(IntentSource::Queued { keys, reach })
    }

    /// Whether some intent of the source meets `need`.
    pub(crate) fn may_meet(&self, need: TemporalIntentReach) -> bool {
        match self {
            IntentSource::Queued { reach, .. } => reach.contains(&need),
            IntentSource::Bound { intents, .. } => intents.iter().any(|intent| intent.reaches(need)),
        }
    }

    /// The Temporal Evolutions the commit's entity writes established, empty
    /// for a queued source and for a commit that established none.
    pub(crate) const fn established(&self) -> &'a [EstablishedEvolution] {
        match self {
            IntentSource::Queued { .. } => &[],
            IntentSource::Bound { established, .. } => established,
        }
    }

    /// Whether some intent of the source states types for an Entity whose
    /// evolution the commit did not establish, so the evolution upsert has a
    /// row to propose. A queued source establishes none.
    pub(crate) fn proposes_evolutions(&self) -> bool {
        match self {
            IntentSource::Queued { .. } => true,
            IntentSource::Bound { intents, established, .. } => {
                let established: HashSet<&str> = established.iter().map(|evolution| evolution.id.as_str()).collect();
                intents
                    .iter()
                    .any(|intent| !intent.entity_type_name_keys.is_empty() && !established.contains(intent.entity_id.as_str()))
            }
        }
    }
}

/// An [`IntentSource`] staged for the statements of one step: a bound
/// source's intents carry no more of their entries than the step reads, and
/// travel as the external argument the statement's source relation names.
pub(crate) struct StagedSource<'a> {
    /// The relation the statements read the intents from.
    relation: StagedRelation<'a>,
    /// The keys of the Temporal Evolutions the application created so far.
    created: &'a [i64],
    /// The source staged.
    source: &'a IntentSource<'a>,
    /// The external arguments the statements of the step carry.
    external: ExternalArguments<'a>,
}

/// Where the staged statements read their intents from.
enum StagedRelation<'a> {
    /// The claimed rows of the queue named by their keys.
    Queued {
        /// The claimed intents' keys.
        keys: &'a [i64],
    },
    /// The commit's intents, bound as one array beside its write identity.
    Bound {
        /// The write identity and instant every intent shares.
        record: &'a WriteRecord,
        /// The expression standing for the bound intents.
        intents: SimpleExpr,
    },
}

impl<'a> StagedSource<'a> {
    /// `source` staged for a step reading `reads` of the entries, with
    /// `created` the keys of the evolutions the application created so far.
    pub(crate) fn new(source: &'a IntentSource<'a>, reads: EntryReads, created: &'a [i64]) -> StagedSource<'a> {
        let mut external = ExternalArguments::default();
        let relation = match source {
            IntentSource::Queued { keys, .. } => StagedRelation::Queued { keys },
            IntentSource::Bound { record, intents, .. } => StagedRelation::Bound {
                record,
                intents: match reads {
                    EntryReads::Identities => external.push(intents.iter().map(TemporalIntentRecord::identities).collect::<Vec<_>>()),
                    EntryReads::IdentitiesAndInstants => external.push(intents.iter().map(TemporalIntentRecord::identities_and_instants).collect::<Vec<_>>()),
                    EntryReads::Everything => external.push(*intents),
                },
            },
        };
        StagedSource {
            relation,
            created,
            source,
            external,
        }
    }

    /// The external arguments the staged statements carry, to bind with them.
    pub(crate) fn into_external(self) -> ExternalArguments<'a> {
        self.external
    }

    /// The source relation under `i`: the claimed rows named by their keys,
    /// or the bound intents beside the write identity and its instant, each
    /// keyed by its position, with `columns` the columns it carries.
    fn relation(&self, columns: IntentColumns) -> SelectStatement {
        let mut relation = Query::select();
        match &self.relation {
            StagedRelation::Queued { keys } => {
                relation
                    .column(Asterisk)
                    .from(TemporalAppendIntents::Table)
                    .and_where(is_any_of(Expr::col(TemporalAppendIntents::IntentKey), keys.iter().copied()));
                if columns == IntentColumns::WithFirstTypedIntent {
                    relation.expr_window_as(
                        first_typed_intent(
                            Expr::col(TemporalAppendIntents::EntityTypeNameKeys),
                            Expr::col(TemporalAppendIntents::IntentKey),
                        ),
                        WindowStatement::partition_by(TemporalAppendIntents::EntityId),
                        FirstTypedIntent,
                    );
                }
            }
            StagedRelation::Bound { record, intents, .. } => {
                relation
                    .expr_as(cast(Expr::val(record.write_id().as_uuid()), PostgresType::Uuid), TemporalAppendIntents::WriteId)
                    .expr_as(
                        cast(Expr::val(record.recorded_at()), PostgresType::Timestamptz),
                        TemporalAppendIntents::RecordedAt,
                    )
                    .exprs(
                        [
                            TemporalAppendIntents::EntityId,
                            TemporalAppendIntents::EntityTypeNameKeys,
                            TemporalAppendIntents::BaseOrdinal,
                            TemporalAppendIntents::Entries,
                        ]
                        .map(|column| Expr::col((Input, column))),
                    )
                    .expr_as(Expr::col((Input, Ordinality)), TemporalAppendIntents::IntentKey)
                    .from_function(unnest_of(cast(intents.clone(), PostgresType::TemporalIntentArray)), Input);
                if columns == IntentColumns::WithFirstTypedIntent {
                    relation.expr_window_as(
                        first_typed_intent(Expr::col((Input, TemporalAppendIntents::EntityTypeNameKeys)), Expr::col((Input, Ordinality))),
                        WindowStatement::partition_by((Input, TemporalAppendIntents::EntityId)),
                        FirstTypedIntent,
                    );
                }
            }
        }
        relation
    }

    /// Whether `key` is the key of a Temporal Evolution the application
    /// created.
    pub(crate) fn is_created_evolution(&self, key: SimpleExpr) -> SimpleExpr {
        is_any_of(key, self.created.iter().copied())
    }

    /// The source staged.
    pub(crate) const fn intent_source(&self) -> &'a IntentSource<'a> {
        self.source
    }
}

/// Read the intents of `source` in `select`, under `i`.
pub(crate) fn source_intents(select: &mut SelectStatement, source: &StagedSource<'_>) {
    source_intents_as(select, source, I);
}

/// Read the intents of `source` in `select` under `alias`, beside the ones
/// under `i`, for a statement that compares one intent with the others.
pub(crate) fn source_intents_as(select: &mut SelectStatement, source: &StagedSource<'_>, alias: impl IntoIden) {
    select.from_subquery(source.relation(IntentColumns::Stored), alias);
}

/// Read every entry of the intents of `source` in `select`: the intents
/// under `i`, each beside its [`FirstTypedIntent`], each entry under `e`.
pub(crate) fn source_entries(select: &mut SelectStatement, source: &StagedSource<'_>) {
    select
        .from_subquery(source.relation(IntentColumns::WithFirstTypedIntent), I)
        .from_function(unnest_of(Expr::col((I, TemporalAppendIntents::Entries))), E);
}

/// The lowest `key` among the intents of one Entity whose `types` are not
/// empty, as a window aggregate partitioned by the Entity: one sort of the
/// source, where a search per intent would scan the source once for each.
fn first_typed_intent(types: SimpleExpr, key: SimpleExpr) -> SimpleExpr {
    Func::min(CaseStatement::new().case(has_elements(types), key)).into()
}

/// One field of the entry under `e`.
pub(crate) fn entry(field: TemporalEntry) -> SimpleExpr {
    Expr::col((E, field))
}

/// One column of the intent under `i`.
pub(crate) fn intent(column: TemporalAppendIntents) -> SimpleExpr {
    Expr::col((I, column))
}

/// The key of the Entity the intent under `i` is about, read by its
/// identifier in a scalar subquery; NULL when no such Entity exists.
///
/// A catalogue row keyed by Entity and attribute is matched against this key
/// rather than against a joined `entities` row. PostgreSQL never turns a
/// scalar subquery into a join, so every equality on the catalogue row then
/// relates it to the intent and its entry alone and lands in one probe. Joined
/// to `entities` instead, the row can be probed by attribute before the Entity
/// is known, reading every row of the attribute for each entry, which the
/// planner picks whenever the statistics understate the table, as they do
/// while a tenant's first writes fill it.
pub(crate) fn intent_entity_key(schema: Option<&DynIden>) -> SimpleExpr {
    let mut key = Query::select();
    key.column((IntentEntity, Entities::EntityKey))
        .from_as(qualified(schema, Entities::Table), IntentEntity)
        .and_where(Expr::col((IntentEntity, Entities::Id)).equals((I, TemporalAppendIntents::EntityId)));
    scalar_subquery(key)
}

/// The write ordinal of the entry under `e`: its intent's base ordinal plus
/// its position, counted from 0.
pub(crate) fn write_ordinal() -> SimpleExpr {
    intent(TemporalAppendIntents::BaseOrdinal).add(Expr::col((E, Ordinality)).sub(1))
}

/// Whether the entry under `e` is one of `kinds`.
pub(crate) fn entry_kind_in(kinds: &[i16]) -> SimpleExpr {
    entry(TemporalEntry::EntryKind).is_in(kinds.iter().copied())
}

/// Whether the entry under `e` is an attribute entry: an observation or the
/// end of an instance.
pub(crate) fn attribute_entry() -> SimpleExpr {
    entry_kind_in(&[TemporalEntryKind::Observation.code(), TemporalEntryKind::Tombstone.code()])
}

/// The latest instant the entry under `e` holds on any clause 4.11 time axis,
/// the instant the activity horizon of its Evolution has to cover.
pub(crate) fn latest_entry_instant() -> SimpleExpr {
    let axes = [
        TemporalEntry::ObservedAt,
        TemporalEntry::CreatedAt,
        TemporalEntry::ModifiedAt,
        TemporalEntry::DeletedAt,
    ];
    Func::greatest(axes.map(entry)).into()
}
