//! The clause 4.8 times one instance is recorded with.

use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::current_state_fold::EvolutionOrigin};
use andromeda_ngsi_ld_lexicon::time::{date_time::NgsiLdDateTime, system_instant::SystemInstant};
use chrono::{DateTime, Utc};

/// The times the broker gives an instance a write adds, or the ones a Snapshot
/// retrieved an instance with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryTimes {
    /// Its `createdAt`, `None` for a deletion recorded without one.
    pub created_at: Option<DateTime<Utc>>,
    /// Its `modifiedAt`, `None` for a deletion recorded without one.
    pub modified_at: Option<DateTime<Utc>>,
    /// Its `deletedAt`, which only a deletion is recorded with.
    pub deleted_at: DateTime<Utc>,
}

impl EntryTimes {
    /// The times of an instance a write accepted at `recorded_at` adds: clause
    /// 4.8 has the broker generate each of them.
    #[must_use]
    pub const fn at(recorded_at: DateTime<Utc>) -> EntryTimes {
        EntryTimes {
            created_at: Some(recorded_at),
            modified_at: Some(recorded_at),
            deleted_at: recorded_at,
        }
    }

    /// The times `instance`, of the origin `origin`, is recorded with at
    /// `recorded_at`. Those a write states are passed over, as output a client
    /// can send back (Table 5.2.5-2), and a captured instance has the ones it
    /// was answered with, the instant of the capture for one its holder left out.
    pub(crate) fn of(instance: &InstanceDocument, origin: EvolutionOrigin, recorded_at: DateTime<Utc>) -> EntryTimes {
        let recorded = EntryTimes::at(recorded_at);
        let answered = EntryTimes::of_deletion(instance, origin, recorded_at);
        EntryTimes {
            created_at: answered.created_at.or(recorded.created_at),
            modified_at: answered.modified_at.or(recorded.modified_at),
            deleted_at: answered.deleted_at,
        }
    }

    /// [`EntryTimes::of`] for the deletion of an Attribute instance, which the
    /// broker dates by its `deletedAt` alone (clauses 4.5.7 and 4.5.8).
    pub(crate) fn of_deletion(instance: &InstanceDocument, origin: EvolutionOrigin, recorded_at: DateTime<Utc>) -> EntryTimes {
        match origin {
            EvolutionOrigin::Written => EntryTimes {
                created_at: None,
                modified_at: None,
                deleted_at: recorded_at,
            },
            EvolutionOrigin::Captured => EntryTimes {
                created_at: instance.created_at().map(SystemInstant::get),
                modified_at: instance.modified_at().map(SystemInstant::get),
                deleted_at: instance.deleted_at().map_or(recorded_at, NgsiLdDateTime::get),
            },
        }
    }
}
