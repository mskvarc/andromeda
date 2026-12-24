//! Which registrations of a tenant are given a copy of a local subscription
//! (clause 5.8.1.4).
//!
//! The companion of the subscription matches the registrations, as it does when
//! it is notified of them (clause 5.12). Two kinds of source are left out beside
//! it. An auxiliary one never holds a copy. One the subscription came from, or
//! passed through on its way, would send it back to where it was made, and each
//! change there would then reach the subscriber twice.
//!
//! Where a subscription came from is read from the `Via` chain it came here with
//! (Table 6.3.18-2). A registration that names no alias is not found in it. A
//! subscription that notifies the receiver of such a broker is a copy that
//! broker placed here all the same, and the chain names the tenant that did. The
//! other tenants of the broker are sources of their own (clause 4.3.6.4) and are
//! given a copy like any other. Where the chain does not say which tenant it was,
//! each keeps the copy it holds and is given none.
//!
//! A database of an earlier release does not say which sources a subscription
//! came through. A source left without a copy may be one of them, so it is left
//! without one until the subscription or its registration changes, as that
//! release left it. A renewal of the registration changes nothing here. A broker that placed the subscription here names itself in
//! the request of each update, so a change that comes from it says so.

use crate::{mapping::CompanionState, receiver::ReceiverEndpoint};
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, tenant::TenantName};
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
    /// The `Via` chain the subscription came here with.
    came_through: Option<Via>,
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
    /// It is to hold one if its registration was updated in a member that decides
    /// on its copies, and keeps the one it holds if it was only renewed.
    /// Something was written of it since the sources the subscription came through
    /// turned out not to be known.
    WantedIfReconsidered,
    /// It is to hold none.
    Unwanted,
}

/// What has become of a registration since the sources a subscription came
/// through turned out not to be known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinceFound {
    /// They are known, or the subscription or the registration was written anew.
    Superseded,
    /// Something of the registration was written.
    Written,
    /// Nothing changed.
    Unchanged,
}

/// Whether a subscription came here through the source of a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Passage {
    /// It passed through it, or was placed here by it.
    Through,
    /// It did not.
    Elsewhere,
    /// The broker of the registration placed it here, and nothing says for which
    /// of its tenants.
    Untold,
}

/// Whether the tenant `registered` of the broker that placed a subscription here
/// is the one that did, as the end of the chain `via` says.
///
/// A named tenant is part of the alias its broker writes, and the default one is
/// not (Table 5.2.40-1). A last hop without a tenant is also what a proxy in
/// front of this broker writes, so a tenant an earlier hop names may be the one.
fn passage_through_tenant(via: &Via, registered: Option<&TenantName>) -> Passage {
    let hops: Vec<Option<TenantName>> = via.pseudonyms().map(ContextSourceAlias::tenant_in).collect();
    let last = hops.last().and_then(Option::as_ref);
    let named = hops.iter().rev().flatten().next();
    let may_be_a_proxy = last.is_none() && named.is_some();
    if may_be_a_proxy && registered.is_none_or(|registered| Some(registered) == named) {
        Passage::Untold
    } else if registered == last {
        Passage::Through
    } else {
        Passage::Elsewhere
    }
}

impl CopyRule {
    /// The rule `companion`, recorded as `state`, gives copies of `subscription`
    /// by.
    pub(crate) fn new(companion: CompiledCsrSubscription, state: CompanionState, subscription: &Subscription) -> CopyRule {
        CopyRule {
            companion,
            came_through: state.came_through,
            origin_unknown_since: state.origin_unknown_since,
            notified: subscription.notification.endpoint.uri.url().clone(), // clone: the rule outlives the read of the subscription
            written: subscription.lifecycle.modified_at,
        }
    }

    /// Whether the rule belongs to the state `subscription` is in.
    pub(crate) fn is_of(&self, subscription: &Subscription) -> bool {
        subscription.lifecycle.modified_at == self.written
    }

    /// The `Via` chain a copy is sent with, extended by this broker (clause
    /// 6.3.18).
    pub(crate) const fn came_through(&self) -> Option<&Via> {
        self.came_through.as_ref()
    }

    /// Whether the source of `registration` is to hold a copy.
    pub(crate) fn demand(&self, registration: &ContextSourceRegistration) -> CopyDemand {
        if registration.access.mode.unwrap_or_default() == ForwardingMode::Auxiliary
            || !csource_subscription_selects_registration(&self.companion, registration)
        {
            return CopyDemand::Unwanted;
        }
        match self.passage_through(registration) {
            Passage::Through => CopyDemand::Unwanted,
            Passage::Untold => CopyDemand::Retained,
            Passage::Elsewhere => match self.since_found(registration) {
                SinceFound::Superseded => CopyDemand::Wanted,
                SinceFound::Written => CopyDemand::WantedIfReconsidered,
                SinceFound::Unchanged => CopyDemand::Retained,
            },
        }
    }

    /// Whether the subscription came here through the source of `registration`.
    ///
    /// An alias names one tenant (Table 5.2.9-1), so where the registration has
    /// one and the chain is recorded, the two decide alone. The endpoint the
    /// subscription notifies says which broker placed it here and not for which
    /// of its tenants, which only the chain does.
    fn passage_through(&self, registration: &ContextSourceRegistration) -> Passage {
        if let (Some(alias), Some(via)) = (&registration.access.context_source_alias, &self.came_through) {
            return if via.contains_pseudonym(alias) {
                Passage::Through
            } else {
                Passage::Elsewhere
            };
        }
        if !ReceiverEndpoint::is_receiver_of(registration.access.endpoint.url(), &self.notified) {
            return Passage::Elsewhere;
        }
        self.came_through
            .as_ref()
            .map_or(Passage::Untold, |via| passage_through_tenant(via, registration.tenant.as_ref()))
    }

    /// What has become of `registration` since the sources the subscription came
    /// through turned out not to be recorded.
    fn since_found(&self, registration: &ContextSourceRegistration) -> SinceFound {
        match (&self.came_through, self.origin_unknown_since) {
            (None, Some(since)) if self.written <= since && registration.lifecycle.created_at <= since => {
                if registration.lifecycle.modified_at <= since {
                    SinceFound::Unchanged
                } else {
                    SinceFound::Written
                }
            }
            (None | Some(_), Some(_) | None) => SinceFound::Superseded,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        copy_rule::{CopyDemand, CopyRule},
        mapping::CompanionState,
    };
    use andromeda_http_headers::via::Via;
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
            came_through: None,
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
            came_through: Via::from_elements(&["1.1 broker-a"]).expect("a readable hop"),
            ..recorded_origin()
        };
        let rule = rule_of(&json!({"entities": [{"type": "https://example.org/Device"}]}), state);
        for (alias, demand) in [("broker-a", CopyDemand::Unwanted), ("broker-b", CopyDemand::Wanted)] {
            let registration = registration_with("https://example.org/Device", "inclusive", &json!({"contextSourceAlias": alias}));
            pretty_assertions::assert_eq!(rule.demand(&registration), demand, "{alias}");
        }
    }

    /// A subscription that notifies the receiver of a registered broker is a copy
    /// a tenant of that broker placed here. A database of an earlier release does
    /// not say which one, and the copy at another tenant (clause 4.3.6.4) works,
    /// so it stays and none is added, whether or not the registration names a
    /// tenant or an alias.
    #[test]
    fn a_copy_at_the_broker_a_subscription_came_from_stays_while_its_tenant_is_not_known() {
        for (endpoint, demand) in [
            (RECEIVER_OF_B, CopyDemand::Retained),
            ("http://broker-b:1056/ngsi-ld/v1/notifications", CopyDemand::Retained),
            ("http://broker-c:1056/ngsi-ld/andromeda/v1/notifications", CopyDemand::Wanted),
            ("http://broker-b:1056/application/notify", CopyDemand::Wanted),
        ] {
            for members in [
                json!({}),
                json!({"contextSourceAlias": "broker-b"}),
                json!({"tenant": "farm"}),
                json!({"tenant": "farm", "contextSourceAlias": "broker-b~farm"}),
            ] {
                let registration = registration_with("https://example.org/Device", "inclusive", &members);
                pretty_assertions::assert_eq!(demand_at(&devices_notified_at(endpoint), &registration), demand, "{endpoint} {members}");
            }
        }
        let other_type = registration_with("https://example.org/Vehicle", "inclusive", &json!({"tenant": "farm"}));
        pretty_assertions::assert_eq!(
            demand_at(&devices_notified_at(RECEIVER_OF_B), &other_type),
            CopyDemand::Unwanted,
            "a registration that does not match keeps none"
        );
    }

    /// A broker takes the notifications of all its tenants at one endpoint, so
    /// the chain says which one placed the subscription here: the alias of the
    /// registration is in it, or the last hop names the registered tenant (Table
    /// 5.2.40-1). A last hop without a tenant may also be a proxy's.
    #[test]
    fn another_tenant_of_the_broker_a_subscription_came_from_is_given_a_copy() {
        let city = json!({"tenant": "city"});
        let farm = json!({"tenant": "farm"});
        for (hops, members, demand) in [
            (
                ["1.1 broker-b~city"].as_slice(),
                json!({"contextSourceAlias": "broker-b~city"}),
                CopyDemand::Unwanted,
            ),
            (&["1.1 broker-b~city"], json!({"contextSourceAlias": "broker-b~farm"}), CopyDemand::Wanted),
            (&["1.1 broker-b~city"], city.clone(), CopyDemand::Unwanted),
            (&["1.1 broker-b~city"], farm.clone(), CopyDemand::Wanted),
            (&["1.1 broker-b~city"], json!({}), CopyDemand::Wanted),
            (&["1.1 broker-b"], json!({}), CopyDemand::Unwanted),
            (&["1.1 broker-b"], farm.clone(), CopyDemand::Wanted),
            (&["1.1 broker-c~farm", "1.1 broker-b~city"], farm.clone(), CopyDemand::Wanted),
            (&["1.1 broker-b~city", "1.1 proxy"], farm, CopyDemand::Wanted),
            (&["1.1 broker-b~city", "1.1 proxy"], city, CopyDemand::Retained),
            (&["1.1 broker-b~city", "1.1 proxy"], json!({}), CopyDemand::Retained),
        ] {
            let state = CompanionState {
                came_through: Via::from_elements(hops).expect("readable hops"),
                ..recorded_origin()
            };
            let registration = registration_with("https://example.org/Device", "inclusive", &members);
            pretty_assertions::assert_eq!(
                rule_of(&devices_notified_at(RECEIVER_OF_B), state).demand(&registration),
                demand,
                "{hops:?} {members}"
            );
        }
    }

    /// A source without a copy may be one the subscription came through while
    /// those are not recorded, so it is given none until either side of the pair
    /// is written again. A renewal writes the registration as well, so what was
    /// written of it decides.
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
        let written = json!({"modifiedAt": "2026-06-01T00:00:00Z"});
        let created = json!({"createdAt": "2026-06-01T00:00:00Z", "modifiedAt": "2026-06-01T00:00:00Z"});
        for (since, registered, demand) in [
            ("2025-01-01T00:00:00Z", json!({}), CopyDemand::Retained),
            ("2025-01-01T00:00:00Z", written, CopyDemand::WantedIfReconsidered),
            ("2025-01-01T00:00:00Z", created, CopyDemand::Wanted),
            ("2023-01-01T00:00:00Z", json!({}), CopyDemand::Wanted),
        ] {
            let registration = registration_with("https://example.org/Device", "inclusive", &registered);
            pretty_assertions::assert_eq!(found_unknown(since).demand(&registration), demand, "{since} {registered}");
        }
        let learned = CompanionState {
            came_through: Via::from_elements(&["1.1 broker-a"]).expect("a readable hop"),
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
