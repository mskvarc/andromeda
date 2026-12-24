//! Which sources answered each instance of a page, before the merge puts their parts
//! together (clauses 4.5.7, 5.7.4.4 and 5.16.1.4).
//!
//! A source can hold two instances alike: of one value, observed at one instant,
//! recorded at two. Over `createdAt` or `modifiedAt` they stand on two pages, and only
//! the holder tells the second from another holder's record of the first. The
//! identifier the capture mints for an unnamed instance carries the sources it came
//! from, and this says which those are. Over `observedAt` and `deletedAt` whatever is
//! alike stands on one page, where the merge tells it, so nothing is held for them.

use crate::executor::entity_holders::EntityHolders;
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_entity::document::{attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, capture_mark::HolderSet, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};

/// The parts the sources answered of the entities of one page, each beside its
/// source.
#[derive(Debug, Default)]
pub(super) struct PageHolders(Vec<(HolderSet, TemporalDocument)>);

impl PageHolders {
    /// Those of `answered`, the page of a query whose pages follow `unsettled_on`,
    /// numbered by `holders`.
    pub(super) fn of(answered: &[ForwardedTemporalEntities], unsettled_on: Option<TimeProp>, holders: &mut EntityHolders) -> PageHolders {
        match unsettled_on {
            Some(TimeProp::Created | TimeProp::Modified) => {}
            Some(TimeProp::Observed | TimeProp::Deleted) | None => return PageHolders::default(),
        }
        let mut parts = Vec::new();
        for answer in answered {
            let source = holders.source(answer.registration_id.as_ref());
            // clone: the merge takes the parts and tells their instances from each other no more
            parts.extend(
                answer
                    .entities
                    .iter()
                    .filter_map(TemporalHistory::instances)
                    .cloned()
                    .map(|part| (source, part)),
            );
        }
        PageHolders(parts)
    }

    /// Whether nothing tells the sources of an instance.
    pub(super) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The sources that answered `instance`, of the attribute `name` of the entity
    /// `entity_id`, or a record of it.
    pub(super) fn of_instance(&self, entity_id: &Identifier, name: &AttributeName, instance: &InstanceDocument) -> HolderSet {
        let is_it = |answered: &InstanceDocument| match (answered.instance_id(), instance.instance_id()) {
            (Some(answered), Some(named)) => answered == named,
            (None, _) | (_, None) => instance.is_restated_by(answered),
        };
        self.0
            .iter()
            .filter(|(_, part)| part.id() == Some(entity_id))
            .filter(|(_, part)| {
                part.entity()
                    .attributes()
                    .get(name)
                    .map_or(&[][..], AttributeMember::instances)
                    .iter()
                    .any(is_it)
            })
            .fold(HolderSet::default(), |holders, (source, _)| holders.with(*source))
    }
}
