//! The entry one Scope observation waits in, and the entries an event a Context
//! Source answered is staged as.
//!
//! Clause 4.18 lets an Entity be in several Scopes at once. Each is an entry of
//! its own, and the instant they share makes them one event.

use crate::{
    error::TemporalStoreError,
    history_members::HistoryMembers,
    history_value_columns::HistoryValueColumns,
    scope_history_value::ScopeHistoryValue,
    semantic_time_axes::SemanticTimeAxes,
    temporal_entry_record::{
        TemporalEntryRecord,
        entry_fields::{Grain, MemberColumns, record},
    },
};
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_postgresql_stored_values::stored_scope_path::StoredScopePath;
use andromeda_temporal::{answered_scope::PlacedScope, scope_entry_kind::ScopeEntryKind};

/// The entry recording `value` as `kind` says, placed on `axes`.
///
/// # Errors
///
/// Returns [`TemporalStoreError`] when the metadata of the entry, which a Scope
/// has none of, does not flatten.
pub(super) fn scope_record(kind: ScopeEntryKind, value: &ScopeHistoryValue, axes: SemanticTimeAxes) -> Result<TemporalEntryRecord, TemporalStoreError> {
    let mut entry = record(
        Grain::scope(kind),
        HistoryValueColumns::of_scope(value),
        MemberColumns::of(HistoryMembers::default())?,
        axes,
    );
    if let Some(stored) = value.path().map(StoredScopePath::from) {
        entry.verbatim_scope_path = Some(String::from(stored.written));
        entry.scope_path = Some(stored.label_path);
    }
    Ok(entry)
}

/// The entries `event` is staged as for a read on `timeproperty`: one for each
/// Scope it sets, or the one of a removal. Each stands at the place of the event
/// on that axis, and on `observedAt`, which tells apart the events at one instant
/// of it. A read asks about no other.
///
/// # Errors
///
/// As for [`scope_record`].
pub(crate) fn placed_scope_entries(event: &PlacedScope, timeproperty: TimeProp) -> Result<Vec<TemporalEntryRecord>, TemporalStoreError> {
    let at = |axis: TimeProp| (axis == timeproperty).then_some(event.at);
    let axes = SemanticTimeAxes {
        observed_at: event.observed_at,
        created_at: at(TimeProp::Created),
        modified_at: at(TimeProp::Modified),
    };
    if event.scopes.is_empty() {
        let removal = ScopeHistoryValue::Tombstone { deleted_at: event.at };
        return Ok(vec![scope_record(ScopeEntryKind::Event, &removal, axes)?]);
    }
    let scopes = event.scopes.iter();
    // clone: the value owns the path its entry spells
    scopes
        .map(|scope| scope_record(ScopeEntryKind::Event, &ScopeHistoryValue::Path(scope.clone()), axes))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::temporal_entry_record::{TemporalEntryRecord, scope_entry::placed_scope_entries};
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_postgresql_stored_values::{scope_value_kind::ScopeValueKind, temporal_entry_kind::TemporalEntryKind};
    use andromeda_temporal::answered_scope::PlacedScope;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;

    fn at() -> DateTime<Utc> {
        "2026-11-06T08:00:00Z".parse().expect("an instant")
    }

    fn observed() -> DateTime<Utc> {
        "2026-11-06T07:00:00Z".parse().expect("an instant")
    }

    fn staged(scopes: &[&str], timeproperty: TimeProp) -> Vec<TemporalEntryRecord> {
        let event = PlacedScope {
            at: at(),
            observed_at: Some(observed()),
            scopes: scopes.iter().map(|scope| scope.parse().expect("a Scope")).collect(),
        };
        placed_scope_entries(&event, timeproperty).expect("the entries build")
    }

    /// Clause 4.18: several Scopes set at once are one event, so their entries
    /// share its instant on the axis read, and the one it was observed at.
    #[test]
    fn each_scope_of_an_event_is_an_entry_at_its_instant() {
        let entries = staged(&["/a/b", "c"], TimeProp::Modified);
        let paths: Vec<_> = entries
            .iter()
            .map(|entry| (entry.scope_path.as_deref(), entry.verbatim_scope_path.as_deref()))
            .collect();
        assert_eq!(paths, vec![(Some("a.b"), Some("/a/b")), (Some("c"), Some("c"))]);
        for entry in &entries {
            assert_eq!((entry.observed_at, entry.created_at, entry.modified_at), (Some(observed()), None, Some(at())));
            assert_eq!(
                (entry.entry_kind, entry.value_kind),
                (TemporalEntryKind::Scope.code(), ScopeValueKind::ScopePath.code())
            );
        }
    }

    #[test]
    fn a_removal_is_one_entry_without_a_scope() {
        let entries = staged(&[], TimeProp::Created);
        let [removal] = entries.as_slice() else {
            panic!("one entry: {entries:?}");
        };
        assert_eq!((removal.created_at, removal.deleted_at), (Some(at()), Some(at())));
        assert_eq!((removal.value_kind, &removal.scope_path), (ScopeValueKind::Tombstone.code(), &None));
    }
}
