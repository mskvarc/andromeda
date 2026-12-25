//! Compiled subscriptions filtering on a `q` written with the example
//! namespace, for the tests of the matching passes.

use crate::{
    compiled::CompiledSubscription,
    geo_filter::SubscriptionGeoFilter,
    notified_members::NotifiedMembers,
    notifying_since::NotifyingSince,
    subscription_query::SubscriptionQuery,
};
use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_ngsi_ld_model::{
    notification::NotificationTrigger,
    subscription::{SubscriptionStatus, standing::SubscriptionStanding},
};
use andromeda_ngsi_ld_query::{
    filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
    name_stage::Written,
    namespace_expander::EXAMPLE_NAMESPACE,
    projection::expanded_projection::ExpandedProjection,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;
use url::Url;

/// An active subscription keyed `key` with no selector, filtering on `q` and
/// `geo_q`, listening to `triggers` and watching every attribute.
pub(crate) fn filtering(key: i64, q: &str, triggers: Vec<NotificationTrigger>, geo_q: SubscriptionGeoFilter) -> CompiledSubscription {
    CompiledSubscription {
        id: format!("urn:ngsi-ld:Subscription:{key}").parse().expect("valid URI"),
        key: SubscriptionKey::try_from(key).expect("a valid key"),
        standing: SubscriptionStanding {
            status: SubscriptionStatus::Active,
            expires_at: None,
        },
        endpoint_uri: Url::parse("http://example.com/notify").expect("valid URL"),
        endpoint_accept: None,
        endpoint_receiver_info: None,
        endpoint_notifier_info: None,
        endpoint_cooldown: None,
        endpoint_timeout: None,
        triggers,
        watched_attrs: None,
        selectors: Vec::new(),
        throttling_secs: None,
        time_interval_secs: None,
        notification_attributes: Vec::new(),
        notification_format: None,
        notification_sys_attrs: SysAttrsInclusion::Strip,
        notification_show_changes: false,
        jsonld_context: None,
        notifying_since: NotifyingSince {
            active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
            selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
        },
        compiled_q: Some(SubscriptionQuery::new(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(q.parse::<Filter<Written>>().expect("the filter parses"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ))),
        compiled_geo_q: geo_q,
        compiled_scope_q: None,
        dataset_id: None,
        notification_join: None,
        notification_join_level: NonZeroU32::MIN,
        local_only: false,
        split_entities: None,
        ngsild_conformance: None,
        lang: None,
        notification_projection: ExpandedProjection::default(),
        notified_members: NotifiedMembers::default(),
    }
}
