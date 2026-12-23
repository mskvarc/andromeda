//! The queued entries of the live branch that replace an instance the history
//! or the queue holds.
//!
//! An attribute entry whose write supplied its `instanceId` replaces the
//! recorded row of that instance on any dataset of the attribute when its intent
//! is applied (clause 4.5.7), and a later queued entry naming the same instance
//! replaces it in turn. A read of the live branch while its queue holds entries
//! leaves the replaced rows out, so it answers as it will once the drain applied
//! them.
//!
//! An entry holds the identifier its write supplied as text, and the UUID of one
//! in the form the broker mints beside it. An instance the broker named itself
//! holds its UUID alone and replaces nothing. A read answers it with that
//! identifier while it is still queued, so a client may write under it before
//! the drain applied it: such an entry is left out as a recorded row is.
//!
//! Nearly no queued intent names an instance, and a history holds thousands of
//! rows. So a read first asks whether the Entity has an intent that does. A read
//! narrowed to one Entity asks by that identifier: a constant or a column of an
//! enclosing row, never one of the rows' own relations. PostgreSQL then answers
//! the question once for an Entity, by one index probe ahead of the rows, and a
//! row tests the answer. By the rows' own column it would probe the index for
//! every row, and read there every intent the Entity has queued. A read of every
//! Entity therefore gathers the Entities with such an intent once, and a row
//! looks its own up among them. Only the rows of an Entity with such an intent
//! are compared with its entries.

use crate::history_source::{
    EvolutionColumns,
    HistoryBranch,
    HistoryOf,
    PendingEntries,
    pending::{ATTRIBUTE_KINDS, entry_kind_in},
};
use andromeda_postgresql_schema::{
    queue::{TemporalAppendEntries, TemporalAppendIntents},
    temporal::AttributeHistory,
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::{cast::cast, literal::int_literal, pg_array::any, pg_type::PostgresType};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::temporal_intent_reach::TemporalIntentReach;
use sea_query::{Condition, Expr, ExprTrait, Func, Iden, IntoIden, Query, SelectStatement, SimpleExpr};

/// Alias `pr`: a queued entry that replaces another row.
#[derive(Iden, Clone, Copy)]
#[iden = "pr"]
pub(crate) struct ReplacingEntry;

/// Alias `pn`: a queued intent holding an entry whose write supplied its
/// `instanceId`.
#[derive(Iden, Clone, Copy)]
#[iden = "pn"]
struct NamingIntent;

/// The queued entries of the attribute `attribute_key` of the Entity
/// `entity_id` whose write supplied their `instanceId`, which the caller
/// narrows to the one it seeks.
pub(crate) fn naming_entries(entity_id: SimpleExpr, attribute_key: SimpleExpr) -> SelectStatement {
    let mut naming = Query::select();
    naming
        .expr(int_literal(1))
        .from_as(TemporalAppendEntries::Table, ReplacingEntry)
        .and_where(Expr::col((ReplacingEntry, TemporalAppendEntries::EntityId)).eq(entity_id))
        .and_where(Expr::col((ReplacingEntry, TemporalEntry::AttributeNameKey)).eq(attribute_key))
        .and_where(Expr::col((ReplacingEntry, TemporalEntry::VerbatimInstanceId)).is_not_null())
        .and_where(entry_kind_in(ReplacingEntry, &ATTRIBUTE_KINDS));
    naming
}

/// The `instanceId` of an instance as one text: the UUID of one in the form the
/// broker mints, else the identifier itself. A row holds one of the two and a
/// UUID is no URI, so two instances have one text only under one `instanceId`,
/// and one equality compares them, which PostgreSQL can hash.
fn instance_key(generated: SimpleExpr, verbatim: SimpleExpr) -> SimpleExpr {
    Func::coalesce([cast(generated, PostgresType::Text), verbatim]).into()
}

/// The [`instance_key`] of the `attribute_history` row under `row`.
#[must_use]
pub fn recorded_instance(row: impl IntoIden) -> SimpleExpr {
    let row = row.into_iden();
    instance_key(
        // clone: the alias names both identifier columns.
        Expr::col((row.clone(), AttributeHistory::GeneratedInstanceId)),
        Expr::col((row, AttributeHistory::VerbatimInstanceId)),
    )
}

/// The [`instance_key`] of the queued attribute entry under `entry`.
pub(crate) fn queued_instance(entry: impl IntoIden) -> SimpleExpr {
    let entry = entry.into_iden();
    instance_key(
        // clone: the alias names both identifier columns.
        Expr::col((entry.clone(), TemporalEntry::GeneratedInstanceId)),
        Expr::col((entry, TemporalEntry::VerbatimInstanceId)),
    )
}

/// Whether no queued intent of the Entity of a row holds an entry whose write
/// supplied its `instanceId`, read from the needs each intent states and never
/// from its entries. `of` is the Entity the read is narrowed to, and `own` the
/// row's identifier, which names it where the read takes every Entity.
fn no_instance_named(of: &HistoryOf, own: SimpleExpr) -> SimpleExpr {
    let mut naming = Query::select();
    naming.from_as(TemporalAppendIntents::Table, NamingIntent).and_where(
        SimpleExpr::Constant(TemporalIntentReach::VerbatimInstance.code().into()).eq(any(Expr::col((NamingIntent, TemporalAppendIntents::EntryNeeds)))),
    );
    let named = || Expr::col((NamingIntent, TemporalAppendIntents::EntityId));
    match of {
        HistoryOf::EveryEntity => {
            naming.expr(named());
            own.not_in_subquery(naming)
        }
        HistoryOf::Entity(id) | HistoryOf::Evolution(EvolutionColumns { id, .. }) => {
            // clone: the identifier stays with the read, which every reader of it shares.
            naming.expr(int_literal(1)).and_where(named().eq(id.clone()));
            Expr::exists(naming).not()
        }
    }
}

/// Whether no queued entry names the instance keyed `instance` of the
/// attribute `attribute_key` of the Entity `entity_id`.
#[must_use]
pub fn unreplaced(entity_id: SimpleExpr, attribute_key: SimpleExpr, instance: SimpleExpr) -> SimpleExpr {
    let mut naming = naming_entries(entity_id, attribute_key);
    naming.and_where(queued_instance(ReplacingEntry).eq(instance));
    Expr::exists(naming).not()
}

/// The instance a row of the attribute history holds, as the queued entries
/// that may name it are sought.
pub(crate) struct HeldInstance {
    /// The identifier of the Entity the row belongs to, read from the row.
    pub(crate) entity_id: SimpleExpr,
    /// The key of the row's attribute.
    pub(crate) attribute_key: SimpleExpr,
    /// The [`instance_key`] of the row.
    pub(crate) instance: SimpleExpr,
}

/// Whether the row holding `held` stays beside the queued entries of the
/// Entities `of` names: none of them names its instance.
pub(crate) fn kept_beside_queued(of: &HistoryOf, held: HeldInstance) -> Condition {
    let HeldInstance {
        entity_id,
        attribute_key,
        instance,
    } = held;
    // clone: the row's Entity is named by its intents and by their entries.
    let asked = of.entity_id_or(entity_id.clone());
    Condition::any()
        .add(no_instance_named(of, entity_id))
        .add(unreplaced(asked, attribute_key, instance))
}

/// Whether a recorded row stays beside the entries `pending` reads, as
/// [`kept_beside_queued`] says of its instance; `None` when it reads none.
pub(crate) fn kept_beside_pending(pending: PendingEntries, of: &HistoryOf, held: HeldInstance) -> Option<Condition> {
    match pending {
        PendingEntries::Unioned => Some(kept_beside_queued(of, held)),
        PendingEntries::Absent => None,
    }
}

/// Every attribute of an Entity whose recorded rows a queued entry replaces,
/// each once, under the grain names [`HistoryGrain::EntityId`] and
/// [`HistoryGrain::AttributeNameKey`]. `None` where `branch` reads no queue.
#[must_use]
pub fn queued_instance_replacements(branch: &HistoryBranch) -> Option<SelectStatement> {
    match branch.pending() {
        PendingEntries::Unioned => {
            let mut grains = Query::select();
            grains
                .distinct()
                .expr_as(Expr::col((ReplacingEntry, TemporalAppendEntries::EntityId)), HistoryGrain::EntityId)
                .expr_as(Expr::col((ReplacingEntry, TemporalEntry::AttributeNameKey)), HistoryGrain::AttributeNameKey)
                .from_as(TemporalAppendEntries::Table, ReplacingEntry)
                .and_where(Expr::col((ReplacingEntry, TemporalEntry::VerbatimInstanceId)).is_not_null())
                .and_where(entry_kind_in(ReplacingEntry, &ATTRIBUTE_KINDS));
            Some(grains)
        }
        PendingEntries::Absent => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::history_source::{
        HistoryBranch,
        HistoryOf,
        PendingEntries,
        instance_replacement::{HeldInstance, kept_beside_pending, queued_instance_replacements, recorded_instance},
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, IntoIden, Query, SelectStatement};

    /// The rows a read of `of` keeps beside the queue as `pending` says.
    fn kept(pending: PendingEntries, of: &HistoryOf) -> Option<SelectStatement> {
        kept_beside_pending(
            pending,
            of,
            HeldInstance {
                entity_id: Expr::col((Alias::new("row"), Alias::new("entity_id"))),
                attribute_key: Expr::col(Alias::new("key")),
                instance: recorded_instance(Alias::new("row")),
            },
        )
        .map(|condition| Query::select().cond_where(condition).to_owned())
    }

    /// Clause 4.5.2.2 has an `instanceId` identify one instance whoever minted
    /// it, so a row is sought by the UUID it holds as by the text, among the
    /// entries whose write supplied the identifier alone.
    #[test]
    fn a_recorded_row_stays_unless_a_queued_entry_names_its_instance() {
        let of = HistoryOf::Entity(Expr::col(Alias::new("id")));
        let statement = kept(PendingEntries::Unioned, &of).expect("a branch reading its queue keeps rows by condition");
        assert_statement_snapshot!("instance-replacement-a-recorded-row-stays-unless-a-queued-entry-names-its-instance", statement);
        assert!(kept(PendingEntries::Absent, &of).is_none());
    }

    /// A read of every Entity gathers the ones with an intent naming an instance
    /// in a subquery that names no row, which PostgreSQL runs once. A question
    /// asked by the row's own identifier would read every intent of its Entity
    /// again for each of its queued entries.
    #[test]
    fn a_read_of_every_entity_gathers_the_entities_with_a_named_instance_once() {
        let statement = kept(PendingEntries::Unioned, &HistoryOf::EveryEntity).expect("a branch reading its queue keeps rows by condition");
        assert_statement_snapshot!(
            "instance-replacement-a-read-of-every-entity-gathers-the-entities-with-a-named-instance-once",
            statement
        );
    }

    /// Clause 4.5.7: only an entry whose write supplied its `instanceId`
    /// replaces a recorded row, and only an attribute entry carries one.
    #[test]
    fn the_replaced_attributes_are_those_a_queued_client_instance_names() {
        let grains = queued_instance_replacements(&HistoryBranch::live()).expect("a branch reading its queue replaces instances");
        assert_statement_snapshot!("instance-replacement-the-replaced-attributes-are-those-a-queued-client-instance-names", grains);
        for branch in [HistoryBranch::live_recorded(), HistoryBranch::recorded_in(Alias::new("snap_1").into_iden())] {
            assert!(queued_instance_replacements(&branch).is_none());
        }
    }
}
