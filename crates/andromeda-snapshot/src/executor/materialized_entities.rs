//! The entities the entity queries of a Snapshot stored in its branch, each with
//! the clause 4.8 times its holders answered.
//!
//! The branch dates an entity at the capture where no holder said when it was
//! created or modified, and then tells that time from an answered one no more.
//! What was answered is therefore kept here for as long as the Snapshot is
//! captured, and so is the instant that dates the Attribute instances a holder
//! answered without a time, so that an entity several queries retrieve does not
//! depend on the order of the queries.

use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use std::collections::HashMap;

/// What the holders of one entity answered of its times.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AnsweredTimes {
    /// The entity's own.
    pub(crate) entity: EntitySystemTimes,
    /// The instant that stands for a time an Attribute instance was answered
    /// without, `None` where this broker alone answered the entity, which knows them
    /// all.
    pub(crate) undated: Option<SystemInstant>,
}

/// The times every entity stored so far was answered with.
#[derive(Debug, Default)]
pub(super) struct MaterializedEntities(HashMap<Identifier, AnsweredTimes>);

impl MaterializedEntities {
    /// Whether a query stored the entity `entity_id`.
    pub(super) fn holds(&self, entity_id: &Identifier) -> bool {
        self.0.contains_key(entity_id)
    }

    /// The times the entity `entity_id` was answered with, none where no query
    /// stored it.
    pub(super) fn times_of(&self, entity_id: &Identifier) -> AnsweredTimes {
        self.0.get(entity_id).copied().unwrap_or_default()
    }

    /// Take in that the entities `stored` are in the branch, each answered with the
    /// times beside it.
    pub(super) fn store(&mut self, stored: Vec<(Identifier, AnsweredTimes)>) {
        self.0.extend(stored);
    }
}
