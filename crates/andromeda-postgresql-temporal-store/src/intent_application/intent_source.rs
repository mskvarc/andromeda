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
    pg_array::is_any_of,
    scalar_subquery::scalar_subquery,
    statement::Statement,
    unnest::{Ordinality, unnest_of},
};
use andromeda_postgresql_stored_values::{temporal_entry_kind::TemporalEntryKind, temporal_intent_reach::TemporalIntentReach};
use sea_query::{DynIden, Expr, ExprTrait, Func, Iden, Query, SelectStatement, SimpleExpr};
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
