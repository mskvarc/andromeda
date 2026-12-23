//! The members an update takes from a reduced copy at a context source
//! (clauses 5.5.8, 5.8.1.4 and 5.8.2.4).
//!
//! The merged subscription a forwarding hook is handed does not say which
//! members the update removed: a deleted member is absent from it. A source
//! holding a reduced copy still has the member, so the deletion is named here
//! for the hook to forward (clause 5.8.2.4 has the copy updated with the
//! original's update, and clause 5.5.8 makes an NGSI-LD Null in it a
//! deletion). Only the members a reduced copy can carry are listed.
//!
//! An update of `splitEntities` takes members too. Clause 5.8.1.4 removes the
//! filters from the copy once entities may be split, while the subscription
//! keeps them, so the filters it held when that member changed are named
//! apart from the ones the update deleted.

use andromeda_ngsi_ld_model::{clearable::Clearable, subscription::Subscription, subscription_request::SubscriptionRequest};
use strum::{EnumIter, IntoEnumIterator};

/// A subscription member a reduced copy carries and an update may delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumIter)]
pub enum DeletableMember {
    /// `subscriptionName`.
    SubscriptionName,
    /// `description`.
    Description,
    /// `entities`.
    Entities,
    /// `watchedAttributes`.
    WatchedAttributes,
    /// `notificationTrigger`.
    NotificationTrigger,
    /// `timeInterval`.
    TimeInterval,
    /// `q`.
    Q,
    /// `geoQ`.
    GeoQ,
    /// `scopeQ`.
    ScopeQ,
    /// `jsonKeys`.
    JsonKeys,
    /// `csf`.
    Csf,
    /// `throttling`.
    Throttling,
    /// `expiresAt`.
    ExpiresAt,
}

/// The members one update took from the copies placed before it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletedMembers {
    /// The members the update fragment deleted.
    deleted: Vec<DeletableMember>,
    /// The filters the subscription held when the update changed its
    /// `splitEntities`, which a copy placed while entities were complete
    /// carries.
    held_across_split: Vec<DeletableMember>,
}

/// Whether `fragment` leaves `existing` with another `splitEntities`.
fn changes_split_entities(fragment: &SubscriptionRequest, existing: &Subscription) -> bool {
    match fragment.split_entities {
        Clearable::Absent => false,
        Clearable::NgsiLdNull => existing.delivery.split_entities.is_some(),
        Clearable::Set(split) => existing.delivery.split_entities != Some(split),
    }
}

/// The filters `existing` holds that a copy carries while entities are
/// complete at every source (clause 5.8.1.4).
fn held_filters(existing: &Subscription) -> Vec<DeletableMember> {
    let filters = &existing.filters;
    [
        (DeletableMember::Q, filters.q.is_some()),
        (DeletableMember::GeoQ, filters.geo_q.is_some()),
        (DeletableMember::ScopeQ, filters.scope_q.is_some()),
        (DeletableMember::JsonKeys, filters.json_keys.is_some()),
    ]
    .into_iter()
    .filter_map(|(filter, held)| held.then_some(filter))
    .collect()
}

impl DeletedMembers {
    /// The members the update `fragment` takes from a copy of `existing`, the
    /// subscription as it stood before the update.
    #[must_use]
    pub fn of(fragment: &SubscriptionRequest, existing: &Subscription) -> DeletedMembers {
        let members = [
            (DeletableMember::SubscriptionName, fragment.subscription_name.is_ngsi_ld_null()),
            (DeletableMember::Description, fragment.description.is_ngsi_ld_null()),
            (DeletableMember::Entities, fragment.entities.is_ngsi_ld_null()),
            (DeletableMember::WatchedAttributes, fragment.watched_attributes.is_ngsi_ld_null()),
            (DeletableMember::NotificationTrigger, fragment.notification_trigger.is_ngsi_ld_null()),
            (DeletableMember::TimeInterval, fragment.time_interval.is_ngsi_ld_null()),
            (DeletableMember::Q, fragment.q.is_ngsi_ld_null()),
            (DeletableMember::GeoQ, fragment.geo_q.is_ngsi_ld_null()),
            (DeletableMember::ScopeQ, fragment.scope_q.is_ngsi_ld_null()),
            (DeletableMember::JsonKeys, fragment.json_keys.is_ngsi_ld_null()),
            (DeletableMember::Csf, fragment.csf.is_ngsi_ld_null()),
            (DeletableMember::Throttling, fragment.throttling.is_ngsi_ld_null()),
            (DeletableMember::ExpiresAt, fragment.expires_at.is_ngsi_ld_null()),
        ];
        DeletedMembers {
            deleted: members.into_iter().filter_map(|(member, deleted)| deleted.then_some(member)).collect(),
            held_across_split: if changes_split_entities(fragment, existing) {
                held_filters(existing)
            } else {
                Vec::new()
            },
        }
    }

    /// Every member a copy can carry: what a copy that missed an update still
    /// holds is not known, so each member the subscription lacks is taken from
    /// it.
    #[must_use]
    pub fn every() -> DeletedMembers {
        DeletedMembers {
            deleted: DeletableMember::iter().collect(),
            held_across_split: DeletableMember::iter().collect(),
        }
    }

    /// Whether the update deleted `member`.
    #[must_use]
    pub fn contains(&self, member: DeletableMember) -> bool {
        self.deleted.contains(&member)
    }

    /// Whether a copy may still carry the filter `member` from before entities
    /// could be split.
    #[must_use]
    pub fn held_across_split(&self, member: DeletableMember) -> bool {
        self.held_across_split.contains(&member)
    }
}

#[cfg(test)]
mod tests {
    use crate::deleted_members::{DeletableMember, DeletedMembers};
    use andromeda_ngsi_ld_model::{subscription::Subscription, subscription_request::SubscriptionRequest};
    use sonic_rs::json;

    fn fragment(members: &sonic_rs::Value) -> SubscriptionRequest {
        sonic_rs::from_value(members).expect("a readable fragment")
    }

    /// A stored subscription whose `splitEntities` is `split`, holding a `q`
    /// and a `scopeQ` and no `geoQ`.
    fn filtered(split: Option<bool>) -> Subscription {
        let mut subscription: Subscription = sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Vehicle"}],
            "q": "\"https://example.org/speed\">10",
            "scopeQ": "/fleet",
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a stored subscription");
        subscription.delivery.split_entities = split;
        subscription
    }

    /// The filters a copy may still carry after `members` updated `existing`.
    fn held_across_split(members: &sonic_rs::Value, existing: &Subscription) -> Vec<DeletableMember> {
        let deleted = DeletedMembers::of(&fragment(members), existing);
        [DeletableMember::Q, DeletableMember::GeoQ, DeletableMember::ScopeQ]
            .into_iter()
            .filter(|filter| deleted.held_across_split(*filter))
            .collect()
    }

    /// Clause 5.8.1.4: the copy carries the filters only while entities are
    /// complete, so an update that changes `splitEntities` names those the
    /// subscription held, and one that leaves it as it was names none.
    #[test]
    fn an_update_of_split_entities_names_the_filters_the_subscription_held() {
        let held = vec![DeletableMember::Q, DeletableMember::ScopeQ];
        for (members, split, expected) in [
            (json!({"splitEntities": true}), Some(false), held.clone()),
            (json!({"splitEntities": true}), None, held.clone()),
            (json!({"splitEntities": "urn:ngsi-ld:null"}), Some(false), held),
            (json!({"splitEntities": true}), Some(true), Vec::new()),
            (json!({"splitEntities": "urn:ngsi-ld:null"}), None, Vec::new()),
            (json!({"throttling": 5}), Some(false), Vec::new()),
        ] {
            pretty_assertions::assert_eq!(held_across_split(&members, &filtered(split)), expected, "{members} over {split:?}");
        }
    }

    #[test]
    fn every_names_each_member_a_copy_can_carry() {
        let every = DeletedMembers::every();
        for member in [DeletableMember::Description, DeletableMember::Q, DeletableMember::ExpiresAt] {
            assert!(every.contains(member) && every.held_across_split(member), "{member:?}");
        }
    }

    /// Clause 5.5.8: a member written as the NGSI-LD Null is deleted, one that
    /// is set or left out is not.
    #[test]
    fn a_member_written_as_the_null_is_deleted_and_a_set_or_absent_member_is_not() {
        let deleted = DeletedMembers::of(
            &fragment(&json!({"expiresAt": "urn:ngsi-ld:null", "description": "kept", "q": "urn:ngsi-ld:null", "csf": "urn:ngsi-ld:null"})),
            &filtered(None),
        );
        assert!(deleted.contains(DeletableMember::ExpiresAt));
        assert!(deleted.contains(DeletableMember::Q));
        assert!(deleted.contains(DeletableMember::Csf));
        assert!(!deleted.contains(DeletableMember::Description));
        assert!(!deleted.contains(DeletableMember::SubscriptionName));
    }

    /// Clause 4.5.0: where an array is required, an array with one single
    /// NGSI-LD Null deletes the member.
    #[test]
    fn an_array_of_one_ngsi_ld_null_deletes_an_array_member() {
        let deleted = DeletedMembers::of(&fragment(&json!({"watchedAttributes": ["urn:ngsi-ld:null"]})), &filtered(None));
        assert!(deleted.contains(DeletableMember::WatchedAttributes));
    }

    #[test]
    fn an_empty_fragment_deletes_nothing() {
        pretty_assertions::assert_eq!(DeletedMembers::of(&fragment(&json!({})), &filtered(None)), DeletedMembers::default());
    }
}
