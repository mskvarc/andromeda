//! An intent source staged for the statements of one step of an application.
//!
//! A staged source holds the slots the source's values are supplied in and
//! what of the source the text of a statement reading it depends on, never a
//! value: a statement built from it is built once for every source of its
//! shape ([`crate::intent_application::step_statement`]). The two sources
//! differ in their relation alone, so the drain and the commit record history
//! through the same statements.

use crate::{
    intent_application::{
        established_rows::EstablishedSlots,
        intent_source::{E, EntryReads, FirstTypedIntent, I, Input, IntentSource},
        queue_guard::QueueGuard,
    },
    temporal_entry_record::TemporalIntentRecord,
};
use andromeda_postgresql_schema::queue::TemporalAppendIntents;
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_array::has_elements,
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_slot::Slot,
    supplied_membership::{SuppliedMembership, is_member_of},
    unnest::{Ordinality, unnest_of},
};
use sea_query::{Asterisk, CaseStatement, Expr, Func, IntoIden, Query, SelectStatement, SimpleExpr, WindowStatement};

/// The columns the source relation carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IntentColumns {
    /// The columns of `temporal_append_intents` alone.
    Stored,
    /// Those and [`FirstTypedIntent`].
    WithFirstTypedIntent,
}

/// An [`IntentSource`] staged for the statements of one step: the slots its
/// values are supplied in, and what of the source the text of a statement
/// reading it depends on. A bound source's intents carry no more of their
/// entries than the step reads.
///
/// It holds no value of the source, so a statement built from it is built
/// for every source of its shape, and two sources of one shape stage equal
/// ones: the slots of a run follow from the shape alone.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct StagedSource {
    /// The relation the statements read the intents from.
    relation: StagedRelation,
    /// The keys of the Temporal Evolutions the application created so far.
    created: SuppliedMembership,
    /// The Temporal Evolutions the commit's entity writes established.
    established: StagedEvolutions,
    /// The Entities whose queued intents hold the statement's writes back;
    /// `None` for a statement that writes whatever the queue holds.
    guard: Option<QueueGuard>,
}

/// Whether a statement reading a source holds its writes back while an
/// intent of the source's Entities is queued.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueCheck {
    /// It writes whatever the queue holds.
    Unchecked,
    /// It writes nothing while one is queued, and answers whether one is
    /// ([`QueueGuard`]). Only a bound source is guarded: a queued source is
    /// the queue itself.
    Guarded,
}

/// Where the staged statements read their intents from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum StagedRelation {
    /// The claimed rows of the queue named by their keys.
    Queued {
        /// The claimed intents' keys.
        keys: SuppliedMembership,
    },
    /// The commit's intents, bound as one array beside its write identity.
    Bound {
        /// The commit's write identity.
        write_id: Slot,
        /// The commit's instant.
        recorded_at: Slot,
        /// The bound intents.
        intents: Slot,
    },
}

/// The Temporal Evolutions the commit's entity writes established, as the
/// evolution statements read them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum StagedEvolutions {
    /// The commit established none, as no queued source does.
    None,
    /// Some, beside intents that propose others to the upsert.
    BesideProposed(EstablishedSlots),
    /// Some, and no intent proposes another.
    Alone(EstablishedSlots),
}

impl StagedSource {
    /// `source` staged for a step reading `reads` of the entries, with
    /// `created` the keys of the evolutions the application created so far,
    /// guarded as `check` says, every value supplied to `arguments`.
    pub(crate) fn new<'a>(
        source: &'a IntentSource<'a>,
        reads: EntryReads,
        created: &'a [i64],
        check: QueueCheck,
        arguments: &mut StatementArguments<'a>,
    ) -> StagedSource {
        let guard = match (check, source) {
            (QueueCheck::Guarded, IntentSource::Bound { intents, .. }) => {
                let mut entity_ids: Vec<&str> = intents.iter().map(|intent| intent.entity_id.as_str()).collect();
                entity_ids.sort_unstable();
                entity_ids.dedup();
                Some(QueueGuard::supplied(arguments, entity_ids))
            }
            (QueueCheck::Unchecked, IntentSource::Queued { .. } | IntentSource::Bound { .. }) | (QueueCheck::Guarded, IntentSource::Queued { .. }) => None,
        };
        let relation = match source {
            IntentSource::Queued { keys, .. } => StagedRelation::Queued {
                keys: arguments.membership(*keys),
            },
            IntentSource::Bound { record, intents, .. } => StagedRelation::Bound {
                write_id: arguments.value(record.write_id().as_uuid()),
                recorded_at: arguments.value(record.recorded_at()),
                intents: match reads {
                    EntryReads::Identities => arguments.external(intents.iter().map(TemporalIntentRecord::identities).collect::<Vec<_>>()),
                    EntryReads::IdentitiesAndInstants => {
                        arguments.external(intents.iter().map(TemporalIntentRecord::identities_and_instants).collect::<Vec<_>>())
                    }
                    EntryReads::Everything => arguments.external(*intents),
                },
            },
        };
        let established = match source.established() {
            [] => StagedEvolutions::None,
            established if source.proposes_evolutions() => StagedEvolutions::BesideProposed(EstablishedSlots::supplied(arguments, established, guard)),
            established => StagedEvolutions::Alone(EstablishedSlots::supplied(arguments, established, guard)),
        };
        StagedSource {
            relation,
            created: arguments.membership(created),
            established,
            guard,
        }
    }

    /// The Entities whose queued intents hold the statement's writes back,
    /// `None` for an unguarded statement.
    pub(crate) const fn guard(&self) -> Option<QueueGuard> {
        self.guard
    }

    /// The source relation under `i`: the claimed rows named by their keys,
    /// or the bound intents beside the write identity and its instant, each
    /// keyed by its position, with `columns` the columns it carries.
    fn relation(&self, columns: IntentColumns) -> SelectStatement {
        let mut relation = Query::select();
        match self.relation {
            StagedRelation::Queued { keys } => {
                relation
                    .column(Asterisk)
                    .from(TemporalAppendIntents::Table)
                    .and_where(is_member_of(Expr::col(TemporalAppendIntents::IntentKey), keys));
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
            StagedRelation::Bound {
                write_id,
                recorded_at,
                intents,
            } => {
                relation
                    .expr_as(cast(write_id.expr(), PostgresType::Uuid), TemporalAppendIntents::WriteId)
                    .expr_as(cast(recorded_at.expr(), PostgresType::Timestamptz), TemporalAppendIntents::RecordedAt)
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
                    .from_function(unnest_of(self.admitted(cast(intents.expr(), PostgresType::TemporalIntentArray))), Input);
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

    /// `value`, or NULL where the guard holds ([`QueueGuard::admitted`]); the
    /// value itself for an unguarded statement.
    fn admitted(&self, value: SimpleExpr) -> SimpleExpr {
        match self.guard {
            Some(guard) => guard.admitted(value),
            None => value,
        }
    }

    /// Whether `key` is the key of a Temporal Evolution the application
    /// created.
    pub(crate) fn is_created_evolution(&self, key: SimpleExpr) -> SimpleExpr {
        is_member_of(key, self.created)
    }

    /// The Temporal Evolutions the commit's entity writes established.
    pub(crate) const fn established(&self) -> StagedEvolutions {
        self.established
    }
}

/// Read the intents of `source` in `select`, under `i`.
pub(crate) fn source_intents(select: &mut SelectStatement, source: &StagedSource) {
    source_intents_as(select, source, I);
}

/// Read the intents of `source` in `select` under `alias`, beside the ones
/// under `i`, for a statement that compares one intent with the others.
pub(crate) fn source_intents_as(select: &mut SelectStatement, source: &StagedSource, alias: impl IntoIden) {
    select.from_subquery(source.relation(IntentColumns::Stored), alias);
}

/// Read every entry of the intents of `source` in `select`: the intents
/// under `i`, each beside its [`FirstTypedIntent`], each entry under `e`.
pub(crate) fn source_entries(select: &mut SelectStatement, source: &StagedSource) {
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
