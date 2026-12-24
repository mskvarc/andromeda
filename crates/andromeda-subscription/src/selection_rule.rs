//! What a subscription has its notifications carry of an entity (clause
//! 5.8.6): the attributes its list in force returns (its `pick`, its `omit`,
//! or its `notification.attributes`) and the instances its `datasetId` selects.

use crate::compiled::CompiledSubscription;
use andromeda_linked_retrieval::narrowing::list::ListInForce;
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    reads::{attribute_change::AttributeChangeKind, attribute_instance_key::AttributeInstanceKey},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::entity_change::EntityChange;
use andromeda_ngsi_ld_query::{dataset_selector::DatasetSelector, projection::attribute_iri_index::AttributeIriIndex};

/// What a subscription selects of every entity it is notified of.
#[derive(Clone, Copy, Debug)]
pub struct SelectionRule<'r> {
    /// The subscription's list in force, its terms by expanded name.
    pub list: ListInForce<'r>,
    /// The subscription's `datasetId` selectors (Table 5.2.12-1).
    pub dataset_ids: Option<&'r [DatasetSelector]>,
}

impl SelectionRule<'_> {
    /// Whether the rule keeps the attribute `name` at all.
    ///
    /// The state keys its attributes by the expanded IRI the terms carry, so
    /// the list matches them without an index.
    #[must_use]
    pub fn keeps_attribute(self, name: &AttributeName) -> bool {
        self.list.returns_attribute(name.as_str(), &AttributeIriIndex::default())
    }

    /// Whether the rule keeps an instance carrying `dataset_id`, `None` being
    /// the default instance, which `@none` selects.
    ///
    /// Clause 5.8.6 includes "only the Attribute instances [...] that match the
    /// datasetId member" of every attribute, `location` and the other
    /// geo-properties of clause 5.2.4 among them.
    #[must_use]
    pub fn keeps_instance(self, dataset_id: Option<&Identifier>) -> bool {
        self.dataset_ids
            .is_none_or(|selectors| selectors.iter().any(|selector| selector.selects(dataset_id)))
    }

    /// Which of the `deleted` instances of `previous`, the state before a
    /// change, a notification reports beside `current`, the state it left:
    /// those the rule keeps, but one the write left in place, which is no
    /// deletion of it.
    pub fn reported_deletions<'k>(
        self,
        previous: &EntityState,
        current: &EntityState,
        deleted: impl IntoIterator<Item = &'k AttributeInstanceKey>,
    ) -> impl Iterator<Item = &'k AttributeInstanceKey> {
        deleted
            .into_iter()
            .filter(move |key| self.keeps_attribute(&key.attr) && self.keeps_instance(key.dataset_id.as_ref()))
            .filter(move |key| holds_instance(previous, key) && !holds_instance(current, key))
    }
}

/// Whether `state` holds the instance `key` names.
fn holds_instance(state: &EntityState, key: &AttributeInstanceKey) -> bool {
    state
        .attributes()
        .get(key.attr.as_str())
        .is_some_and(|held| held.contains(key.dataset_id.as_ref()))
}

impl CompiledSubscription {
    /// The selection applied to every entity this subscription is notified of.
    #[must_use]
    pub fn selection_rule(&self) -> SelectionRule<'_> {
        SelectionRule {
            list: self.list_in_force(),
            dataset_ids: self.dataset_id.as_deref(),
        }
    }

    /// The instances `change` deleted of the attributes this subscription
    /// watches: with `watchedAttributes` it is told about those alone.
    pub fn watched_deletions<'c>(&'c self, change: &'c EntityChange) -> impl Iterator<Item = &'c AttributeInstanceKey> {
        change
            .instances
            .iter()
            .filter(|instance| instance.kind == AttributeChangeKind::Deleted)
            .filter(|instance| self.watched_attrs.as_ref().is_none_or(|watched| watched.contains(instance.key.attr.as_str())))
            .map(|instance| &instance.key)
    }
}
