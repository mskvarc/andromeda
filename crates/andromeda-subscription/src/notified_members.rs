//! Whether a notification has an entity to carry (clause 5.8.6).
//!
//! The `pick` and `omit` of a subscription reduce "every Entity within the
//! payload body" as those of a Query do (clause 5.7.2.5), after its `datasetId`
//! left out the instances it does not name. An entity they leave no member of
//! is no Entity to notify of, by the rule a Query leaves it out by
//! ([`ProjectedMembers`]), and "If there are no matching Entities, no
//! Notification is sent". A `notification.attributes` list and a `datasetId`
//! alone keep the `id` and the `type`, so they leave every entity a member.
//!
//! The rule is read where a change is recorded for delivery, so nothing waits
//! in the queue for an entity that is not notified, and once more when the
//! notification is about to be sent, as the instances stand then.

use crate::{change_readings::ChangedStates, compiled::CompiledSubscription};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::entity_change::{EntityChange, EntityLifecycle};
use andromeda_ngsi_ld_query::{
    dataset_selector::{DatasetFilter, DatasetSelector},
    projection::{expanded_projection::ExpandedProjection, projected_members::ProjectedMembers},
};
use chrono::{DateTime, Utc};

/// What an entity has to carry for a notification to hold a member of it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NotifiedMembers {
    /// What the `pick` and the `omit` require of the entity.
    pub projected: ProjectedMembers,
    /// The datasets the instances of those members are read in; every one when
    /// the projection leaves every entity a member.
    pub datasets: DatasetFilter,
}

impl NotifiedMembers {
    /// What `projection` requires of an entity narrowed to `dataset_ids`.
    #[must_use]
    pub fn of(projection: &ExpandedProjection, dataset_ids: Option<&[DatasetSelector]>) -> NotifiedMembers {
        let projected = ProjectedMembers::of(projection);
        let datasets = if projected.constrains() {
            DatasetFilter::from_selectors(dataset_ids.unwrap_or_default())
        } else {
            DatasetFilter::Unfiltered
        };
        NotifiedMembers { projected, datasets }
    }

    /// Whether `state`, as it stands at `now`, keeps a member.
    #[must_use]
    pub fn left_in(&self, state: &EntityState, now: DateTime<Utc>) -> bool {
        let standing = state.standing_attributes_in(&self.datasets, now).map(AttributeName::as_str);
        self.projected.admits(standing, state.scope_presence())
    }
}

impl CompiledSubscription {
    /// Whether the notification of `change`, which moved the entity through
    /// `states`, carries a member of it at `now`.
    ///
    /// A deletion of the entity is notified by its `deletedAt` whatever the
    /// subscription lists. Any other change leaves the members the entity still
    /// has and the attributes it reports deleted. Without the state the change
    /// left there is nothing to read the rule on, and the change stands.
    #[must_use]
    pub fn notifies_a_member(&self, change: &EntityChange, states: ChangedStates<'_>, now: DateTime<Utc>) -> bool {
        let current = match (change.lifecycle, states.current) {
            (EntityLifecycle::Deleted, _) | (EntityLifecycle::Created | EntityLifecycle::Modified, None) => return true,
            (EntityLifecycle::Created | EntityLifecycle::Modified, Some(current)) => current,
        };
        self.notified_members.left_in(current, now) || self.reports_a_deletion(change, states.previous, current)
    }

    /// Whether the notification of `change` reports the deletion of an instance
    /// `previous` held and `current` does not.
    fn reports_a_deletion(&self, change: &EntityChange, previous: Option<&EntityState>, current: &EntityState) -> bool {
        previous.is_some_and(|previous| {
            self.selection_rule()
                .reported_deletions(previous, current, self.watched_deletions(change))
                .next()
                .is_some()
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        change_readings::ChangedStates,
        compilation::compile_subscription,
        compiled::CompiledSubscription,
        notifying_since::NotifyingSince,
        stored_subscription::StoredSubscription,
    };
    use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
    use andromeda_ngsi_ld_entity::{
        entity_state::EntityState,
        reads::{
            attribute_change::{AttributeChange, AttributeChangeKind},
            attribute_instance_key::AttributeInstanceKey,
        },
    };
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use andromeda_ngsi_ld_model::entity_change::{EntityChange, EntityLifecycle};
    use andromeda_ngsi_ld_query::{filter::language_matching::LanguageMatching, projection::written_projection_list::WrittenProjectionList};
    use chrono::{DateTime, Utc};
    use sonic_rs::{JsonContainerTrait, Value, json};

    const HUMIDITY: &str = "https://example.org/humidity";
    const LEVEL: &str = "https://example.org/level";
    const RAW: &str = "https://example.org/raw";
    const DATASET: &str = "urn:ngsi-ld:Dataset:a";

    /// The stored tree of one clause 4.21 string per element.
    fn stored(text: &[&str]) -> Value {
        let lists: Vec<WrittenProjectionList> = text.iter().map(|raw| raw.parse().expect("valid projection list")).collect();
        sonic_rs::to_string(&lists)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("serializes")
    }

    /// A subscription on every Room with `members`, whose notification has
    /// `notification` beside its endpoint.
    fn subscription(notification: &Value, members: &Value) -> CompiledSubscription {
        let mut subscription = json!({
            "id": "urn:ngsi-ld:Subscription:rooms",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Room"}],
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        for (member, value) in members.as_object().expect("members are an object") {
            subscription[member] = value.clone();
        }
        for (member, value) in notification.as_object().expect("the notification members are an object") {
            subscription["notification"][member] = value.clone();
        }
        compile_subscription(
            &StoredSubscription {
                key: SubscriptionKey::try_from(1).expect("a valid key"),
                subscription: sonic_rs::from_value(&subscription).expect("valid subscription"),
                notifying_since: NotifyingSince {
                    active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                    selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                },
            },
            LanguageMatching::TagEquality,
        )
    }

    /// A Property of the dataset `dataset`, valid until 2030.
    fn property(dataset: Option<&str>) -> Value {
        let mut instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}],
            "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": "2030-01-01T00:00:00Z"}]
        });
        if let Some(dataset) = dataset {
            instance["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset}]);
        }
        instance
    }

    /// A Room with a scope and the attributes `held`, each the default instance
    /// or the one of [`DATASET`].
    fn room(held: &[(&str, Option<&str>)]) -> EntityState {
        let mut room = json!({
            "@id": "urn:ngsi-ld:Room:1",
            "@type": ["https://example.org/Room"],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid"}]
        });
        for (name, dataset) in held {
            room[*name] = json!([property(*dataset)]);
        }
        EntityState::from_slice(&sonic_rs::to_vec(&json!([room])).expect("JSON")).expect("a stored entity decodes")
    }

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("instant parses").get()
    }

    fn change(lifecycle: EntityLifecycle, kind: AttributeChangeKind, attribute: &str) -> EntityChange {
        EntityChange::new(
            lifecycle,
            vec![AttributeChange {
                key: AttributeInstanceKey {
                    attr: attribute.parse().expect("valid attribute name"),
                    dataset_id: None,
                },
                kind,
            }],
        )
    }

    /// Clause 5.8.6: a list that keeps no member of the entity leaves nothing
    /// to notify of. `id` and `type` are members, and `notification.attributes`
    /// and a `datasetId` alone keep both.
    #[test]
    fn a_list_leaving_no_member_owes_no_notification() {
        let current = room(&[(LEVEL, None), (RAW, Some(DATASET))]);
        let created = change(EntityLifecycle::Created, AttributeChangeKind::Created, LEVEL);
        let states = ChangedStates {
            current: Some(&current),
            previous: None,
        };
        let now = instant("2026-01-01T00:00:00Z");
        for (notification, members, notified) in [
            (json!({"pick": stored(&[HUMIDITY])}), json!({}), false),
            (json!({"pick": stored(&[LEVEL])}), json!({}), true),
            (json!({"pick": stored(&[LEVEL])}), json!({"datasetId": [DATASET]}), false),
            (json!({"pick": stored(&[LEVEL])}), json!({"datasetId": ["@none"]}), true),
            (json!({"pick": stored(&[RAW])}), json!({"datasetId": [DATASET]}), true),
            (json!({"pick": stored(&["id", HUMIDITY])}), json!({}), true),
            (json!({"pick": stored(&["scope"])}), json!({}), true),
            (json!({"omit": stored(&["id", "type", "scope", LEVEL, RAW])}), json!({}), false),
            (json!({"omit": stored(&["id", "type", "scope", LEVEL])}), json!({}), true),
            (json!({"omit": stored(&["id", "type", "scope", LEVEL])}), json!({"datasetId": ["@none"]}), false),
            (json!({"attributes": [HUMIDITY]}), json!({}), true),
            (json!({}), json!({"datasetId": ["urn:ngsi-ld:Dataset:other"]}), true),
        ] {
            let subscription = subscription(&notification, &members);
            pretty_assertions::assert_eq!(
                subscription.notifies_a_member(&created, states, now),
                notified,
                "{notification} beside {members}"
            );
        }
    }

    /// Clause 4.22: an instance past its `expiresAt` when the notification is
    /// sent is no member of it.
    #[test]
    fn an_attribute_expired_when_the_notification_is_sent_leaves_no_member() {
        let current = room(&[(LEVEL, None)]);
        let created = change(EntityLifecycle::Created, AttributeChangeKind::Created, LEVEL);
        let states = ChangedStates {
            current: Some(&current),
            previous: None,
        };
        let level = subscription(&json!({"pick": stored(&[LEVEL])}), &json!({}));
        assert!(level.notifies_a_member(&created, states, instant("2029-12-31T23:59:59Z")));
        assert!(!level.notifies_a_member(&created, states, instant("2030-01-01T00:00:00Z")));
    }

    /// Clause 5.8.6: the deletion of an attribute is reported under its name,
    /// so it is a member of the notification of a subscription the deletion is
    /// told to.
    #[test]
    fn a_reported_deletion_is_a_member_of_the_notification() {
        let (previous, current) = (room(&[(LEVEL, None), (HUMIDITY, None)]), room(&[(LEVEL, None)]));
        let deleted = change(EntityLifecycle::Modified, AttributeChangeKind::Deleted, HUMIDITY);
        let states = ChangedStates {
            current: Some(&current),
            previous: Some(&previous),
        };
        let now = instant("2026-01-01T00:00:00Z");
        for (notification, members, notified) in [
            (json!({"pick": stored(&[HUMIDITY])}), json!({}), true),
            (json!({"pick": stored(&[RAW])}), json!({}), false),
            (json!({"pick": stored(&[HUMIDITY])}), json!({"watchedAttributes": [LEVEL]}), false),
            (json!({"pick": stored(&[HUMIDITY])}), json!({"datasetId": [DATASET]}), false),
        ] {
            let subscription = subscription(&notification, &members);
            pretty_assertions::assert_eq!(
                subscription.notifies_a_member(&deleted, states, now),
                notified,
                "{notification} beside {members}"
            );
        }
    }

    /// Clause 5.8.6 notifies the deletion of an entity by its `deletedAt`
    /// whatever a subscription lists.
    #[test]
    fn the_deletion_of_an_entity_is_notified_whatever_is_listed() {
        let removed = room(&[(LEVEL, None)]);
        let deletion = change(EntityLifecycle::Deleted, AttributeChangeKind::Deleted, LEVEL);
        let states = ChangedStates {
            current: None,
            previous: Some(&removed),
        };
        let subscription = subscription(&json!({"pick": stored(&[HUMIDITY])}), &json!({}));
        assert!(subscription.notifies_a_member(&deletion, states, instant("2026-01-01T00:00:00Z")));
    }
}
