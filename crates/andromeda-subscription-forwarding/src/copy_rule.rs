//! Which registrations of a tenant are given a copy of a local subscription
//! (clause 5.8.1.4).
//!
//! The companion of the subscription matches the registrations, as it does when
//! it is notified of them (clause 5.12). Two kinds of source are left out beside
//! it. An auxiliary one never holds a copy. One the subscription came from, or
//! passed through on its way, would send it back to where it was made, and each
//! change there would then reach the subscriber twice.
//!
//! Where a subscription came from is read from the context sources its creating
//! request had passed through (Table 6.3.18-2) and from the endpoint it
//! notifies: a subscription that notifies the receiver of a registered broker is
//! a copy that broker placed here, whether or not either names an alias.
//!
//! A database of an earlier release does not say which sources a subscription
//! came through. A source left without a copy may be one of them, so it is left
//! without one until the subscription or its registration changes, as that
//! release left it. A broker that placed the subscription here names itself in
//! the request of each update, so a change that comes from it says so.

use crate::{mapping::CompanionState, receiver::ReceiverEndpoint};
use andromeda_ngsi_ld_lexicon::context_source_pseudonym::ContextSourcePseudonym;
use andromeda_ngsi_ld_model::{
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    subscription::Subscription,
};
use andromeda_subscription::{compiled::CompiledCsrSubscription, csource_matching::csource_subscription_selects_registration};
use chrono::{DateTime, Utc};
use url::Url;

/// Which registrations of the tenant are given a copy of one local
/// subscription, as it stood when the rule was read.
pub(crate) struct CopyRule {
    /// The companion as the matcher its notifications are decided by (clauses
    /// 5.11.2.4 and 5.12).
    companion: CompiledCsrSubscription,
    /// The context sources the subscription came through.
    encountered_sources: Vec<ContextSourcePseudonym>,
    /// Since when it is known that those sources were not recorded.
    origin_unknown_since: Option<DateTime<Utc>>,
    /// The endpoint the subscription notifies.
    notified: Url,
    /// When the state of the subscription the rule belongs to was written.
    written: DateTime<Utc>,
}

/// Whether the source of a registration is to hold a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyDemand {
    /// It is to hold one.
    Wanted,
    /// It keeps the one it holds and is given none.
    Retained,
    /// It is to hold none.
    Unwanted,
}

impl CopyRule {
    /// The rule `companion`, recorded as `state`, gives copies of `subscription`
    /// by.
    pub(crate) fn new(companion: CompiledCsrSubscription, state: CompanionState, subscription: &Subscription) -> CopyRule {
        CopyRule {
            companion,
            encountered_sources: state.encountered_sources,
            origin_unknown_since: state.origin_unknown_since,
            notified: subscription.notification.endpoint.uri.url().clone(), // clone: the rule outlives the read of the subscription
            written: subscription.lifecycle.modified_at,
        }
    }

    /// Whether the rule belongs to the state `subscription` is in.
    pub(crate) fn is_of(&self, subscription: &Subscription) -> bool {
        subscription.lifecycle.modified_at == self.written
    }

    /// Whether the source of `registration` is to hold a copy.
    pub(crate) fn demand(&self, registration: &ContextSourceRegistration) -> CopyDemand {
        if self.came_through(registration)
            || registration.access.mode.unwrap_or_default() == ForwardingMode::Auxiliary
            || !csource_subscription_selects_registration(&self.companion, registration)
        {
            CopyDemand::Unwanted
        } else if self.stands_as_found(registration) {
            CopyDemand::Retained
        } else {
            CopyDemand::Wanted
        }
    }

    /// Whether the subscription passed through the source of `registration`, or
    /// was placed here by it.
    ///
    /// The endpoint the subscription notifies says which broker placed it and
    /// not for which of its tenants. Where the sources it came through are
    /// recorded and the registration names its own alias, that alias is one
    /// tenant's (Table 5.2.9-1), so it decides alone.
    fn came_through(&self, registration: &ContextSourceRegistration) -> bool {
        match &registration.access.context_source_alias {
            Some(alias) if !self.encountered_sources.is_empty() => self.encountered_sources.contains(alias),
            Some(_) | None => ReceiverEndpoint::is_receiver_of(registration.access.endpoint.url(), &self.notified),
        }
    }

    /// Whether neither the subscription nor `registration` has changed since the
    /// sources the subscription came through turned out not to be recorded, and
    /// none was learned.
    fn stands_as_found(&self, registration: &ContextSourceRegistration) -> bool {
        self.encountered_sources.is_empty()
            && self
                .origin_unknown_since
                .is_some_and(|since| self.written <= since && registration.lifecycle.modified_at <= since)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        copy_rule::{CopyDemand, CopyRule},
        mapping::CompanionState,
    };
    use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription};
    use andromeda_subscription::compilation::compile_csource_subscription;
    use chrono::{DateTime, Utc};
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};

    /// Where the broker registered at `http://broker-b:1056` takes the
    /// notifications of the copies it placed.
    const RECEIVER_OF_B: &str = "http://broker-b:1056/ngsi-ld/andromeda/v1/notifications";

    /// A stored context source filter selecting the registrations whose `tier`
    /// is "gold", its property term expanded.
    const GOLD_TIER: &str = r#""https://uri.etsi.org/ngsi-ld/default-context/tier"=="gold""#;

    fn registration(entity_type: &str, mode: &str) -> ContextSourceRegistration {
        registration_with(entity_type, mode, &json!({}))
    }

    /// A registration of `entity_type` in `mode` that also holds the members of
    /// `members`, an object.
    fn registration_with(entity_type: &str, mode: &str, members: &Value) -> ContextSourceRegistration {
        let mut document = json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:b",
            "type": "ContextSourceRegistration",
            "endpoint": "http://broker-b:1056",
            "mode": mode,
            "information": [{"entities": [{"type": entity_type}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(members)) = (document.as_object_mut(), members.as_object()) {
            for (key, value) in members {
                target.insert(key, value.clone());
            }
        }
        sonic_rs::from_value(&document).expect("valid registration")
    }

    /// A local subscription holding the members of `members`, an object, beside
    /// its notification and its generated members.
    fn local_subscription(members: &Value) -> Subscription {
        let mut document = json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "notification": {"endpoint": {"uri": "http://subscriber/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(members)) = (document.as_object_mut(), members.as_object()) {
            for (key, value) in members {
                target.insert(key, value.clone());
            }
        }
        sonic_rs::from_value(&document).expect("valid subscription")
    }

    /// A companion nothing beyond its creation is recorded of.
    fn recorded_origin() -> CompanionState {
        CompanionState {
            id: Some("urn:ngsi-ld:Subscription:companion".parse().expect("a URI")),
            encountered_sources: Vec::new(),
            origin_unknown_since: None,
            debt: None,
        }
    }

    /// The rule a companion holding `members`, recorded as `state`, gives copies
    /// of a subscription with those members by.
    fn rule_of(members: &Value, state: CompanionState) -> CopyRule {
        let subscription = local_subscription(members);
        CopyRule::new(compile_csource_subscription(&subscription), state, &subscription)
    }

    /// What the companion holding `members` calls for at `registration`, for a
    /// subscription that came through no context source.
    fn demand_at(members: &Value, registration: &ContextSourceRegistration) -> CopyDemand {
        rule_of(members, recorded_origin()).demand(registration)
    }

    /// The members of a subscription to devices that notifies `endpoint`.
    fn devices_notified_at(endpoint: &str) -> Value {
        json!({
            "entities": [{"type": "https://example.org/Device"}],
            "notification": {"endpoint": {"uri": endpoint}}
        })
    }

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse().expect("an instant")
    }

    /// Clause 5.8.1.4 has a copy at exclusive, redirect and inclusive sources
    /// alone, so an auxiliary source is given none, as one whose registration
    /// does not match is not.
    #[test]
    fn a_matching_registration_of_any_mode_but_auxiliary_is_given_a_copy() {
        let devices = json!({"entities": [{"type": "https://example.org/Device"}]});
        for (entity_type, mode, demand) in [
            ("https://example.org/Device", "inclusive", CopyDemand::Wanted),
            ("https://example.org/Device", "exclusive", CopyDemand::Wanted),
            ("https://example.org/Device", "redirect", CopyDemand::Wanted),
            ("https://example.org/Device", "auxiliary", CopyDemand::Unwanted),
            ("https://example.org/Vehicle", "inclusive", CopyDemand::Unwanted),
        ] {
            pretty_assertions::assert_eq!(demand_at(&devices, &registration(entity_type, mode)), demand, "{entity_type} {mode}");
        }
    }

    /// Table 6.3.18-2: a source the subscription came through is given no copy,
    /// which would return the subscription to the broker that forwarded it.
    #[test]
    fn a_source_the_subscription_came_through_is_given_no_copy() {
        let state = CompanionState {
            encountered_sources: vec!["broker-a".parse().expect("a pseudonym")],
            ..recorded_origin()
        };
        let rule = rule_of(&json!({"entities": [{"type": "https://example.org/Device"}]}), state);
        for (alias, demand) in [("broker-a", CopyDemand::Unwanted), ("broker-b", CopyDemand::Wanted)] {
            let registration = registration_with("https://example.org/Device", "inclusive", &json!({"contextSourceAlias": alias}));
            pretty_assertions::assert_eq!(rule.demand(&registration), demand, "{alias}");
        }
    }

    /// A subscription that notifies the receiver of a registered broker is a
    /// copy that broker placed here. Its creating request may have named no
    /// pseudonym, and a database of an earlier release does not hold the ones it
    /// named, so the endpoint says it whether or not the registration has an
    /// alias.
    #[test]
    fn the_broker_a_subscription_notifies_the_receiver_of_is_given_no_copy() {
        for (endpoint, demand) in [
            (RECEIVER_OF_B, CopyDemand::Unwanted),
            ("http://broker-b:1056/ngsi-ld/v1/notifications", CopyDemand::Unwanted),
            ("http://broker-c:1056/ngsi-ld/andromeda/v1/notifications", CopyDemand::Wanted),
            ("http://broker-b:1056/application/notify", CopyDemand::Wanted),
        ] {
            for alias in [json!({}), json!({"contextSourceAlias": "broker-b"})] {
                let registration = registration_with("https://example.org/Device", "inclusive", &alias);
                pretty_assertions::assert_eq!(demand_at(&devices_notified_at(endpoint), &registration), demand, "{endpoint} {alias}");
            }
        }
    }

    /// A broker registered once for each of its tenants takes the notifications
    /// of all of them at one endpoint, so the alias of the registration says
    /// which one the subscription came through.
    #[test]
    fn another_tenant_of_the_broker_a_subscription_came_from_is_given_a_copy() {
        let state = CompanionState {
            encountered_sources: vec!["broker-b-city".parse().expect("a pseudonym")],
            ..recorded_origin()
        };
        let rule = rule_of(&devices_notified_at(RECEIVER_OF_B), state);
        for (members, demand) in [
            (json!({"contextSourceAlias": "broker-b-city"}), CopyDemand::Unwanted),
            (json!({"contextSourceAlias": "broker-b-farm"}), CopyDemand::Wanted),
            (json!({}), CopyDemand::Unwanted),
        ] {
            let registration = registration_with("https://example.org/Device", "inclusive", &members);
            pretty_assertions::assert_eq!(rule.demand(&registration), demand, "{members}");
        }
    }

    /// A source without a copy may be one the subscription came through while
    /// those are not recorded, so it is given none until either side of the pair
    /// is written again.
    #[test]
    fn a_pair_nothing_changed_since_its_origin_was_found_unknown_keeps_what_it_has() {
        let members = json!({"entities": [{"type": "https://example.org/Device"}]});
        let found_unknown = |since: &str| {
            let state = CompanionState {
                origin_unknown_since: Some(instant(since)),
                ..recorded_origin()
            };
            rule_of(&members, state)
        };
        let changed = json!({"modifiedAt": "2026-06-01T00:00:00Z"});
        for (since, registered, demand) in [
            ("2025-01-01T00:00:00Z", json!({}), CopyDemand::Retained),
            ("2025-01-01T00:00:00Z", changed, CopyDemand::Wanted),
            ("2023-01-01T00:00:00Z", json!({}), CopyDemand::Wanted),
        ] {
            let registration = registration_with("https://example.org/Device", "inclusive", &registered);
            pretty_assertions::assert_eq!(found_unknown(since).demand(&registration), demand, "{since} {registered}");
        }
        let learned = CompanionState {
            encountered_sources: vec!["broker-a".parse().expect("a pseudonym")],
            origin_unknown_since: Some(instant("2025-01-01T00:00:00Z")),
            ..recorded_origin()
        };
        pretty_assertions::assert_eq!(
            rule_of(&members, learned).demand(&registration("https://example.org/Device", "inclusive")),
            CopyDemand::Wanted,
            "the origin is known once a request named it"
        );
        pretty_assertions::assert_eq!(
            found_unknown("2025-01-01T00:00:00Z").demand(&registration("https://example.org/Vehicle", "inclusive")),
            CopyDemand::Unwanted,
            "a source whose registration does not match keeps none"
        );
    }

    #[test]
    fn a_rule_belongs_to_the_state_of_the_subscription_it_was_read_from() {
        let members = json!({"entities": [{"type": "https://example.org/Device"}]});
        let rule = rule_of(&members, recorded_origin());
        assert!(rule.is_of(&local_subscription(&members)));
        assert!(!rule.is_of(&local_subscription(&json!({"modifiedAt": "2024-01-01T00:00:01Z"}))));
    }

    /// Table 5.2.12-1 and clause 5.11.2.4: a companion holding the
    /// subscription's `csf` gives a copy to a source whose registration meets
    /// it and none to one whose registration does not, or holds no `tier`.
    #[test]
    fn only_the_sources_meeting_the_context_source_filter_are_given_a_copy() {
        let companion = json!({"entities": [{"type": "https://example.org/Device"}], "csf": GOLD_TIER});
        let tier = "https://uri.etsi.org/ngsi-ld/default-context/tier";
        for (members, demand) in [
            (json!({tier: {"type": "Property", "value": "gold"}}), CopyDemand::Wanted),
            (json!({tier: {"type": "Property", "value": "silver"}}), CopyDemand::Unwanted),
            (json!({}), CopyDemand::Unwanted),
        ] {
            let registration = registration_with("https://example.org/Device", "inclusive", &members);
            pretty_assertions::assert_eq!(demand_at(&companion, &registration), demand, "{members}");
        }
    }

    /// Clause 5.12: a companion holding the subscription's `datasetId` gives a
    /// copy to a source whose registration shares one or lists none, and none
    /// to one whose registration lists only others.
    #[test]
    fn only_the_sources_sharing_a_dataset_id_are_given_a_copy() {
        let companion = json!({"entities": [{"type": "https://example.org/Device"}], "datasetId": ["urn:ngsi-ld:Dataset:a"]});
        for (members, demand) in [
            (json!({"datasetId": ["urn:ngsi-ld:Dataset:b", "urn:ngsi-ld:Dataset:a"]}), CopyDemand::Wanted),
            (json!({}), CopyDemand::Wanted),
            (json!({"datasetId": ["urn:ngsi-ld:Dataset:b", "@none"]}), CopyDemand::Unwanted),
        ] {
            let registration = registration_with("https://example.org/Device", "inclusive", &members);
            pretty_assertions::assert_eq!(demand_at(&companion, &registration), demand, "{members}");
        }
    }
}
