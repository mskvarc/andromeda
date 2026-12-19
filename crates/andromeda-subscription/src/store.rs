//! The subscription store ports, one per capability their callers use, and
//! the field sets a subscription is written with.
//!
//! The ports serve both entity subscriptions (clause 5.8) and context-source
//! subscriptions (clause 5.11): the two differ in what they select and how
//! they are notified, not in how they are stored.

pub mod interval_schedule;
pub mod notification_accounting;
pub mod subscription_lookup;
pub mod subscription_records;

use andromeda_http_headers::language::LanguageFilter;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, spec_version::SpecVersion};
use andromeda_ngsi_ld_model::{
    entity_selector::EntitySelector,
    notification::NotificationTrigger,
    query::temporal_query::TemporalQuery,
    subscription::NotificationParams,
};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    filter::Filter,
    geo::geo_constraint::GeoConstraint,
    name_stage::Expanded,
    scope::scope_query::ScopeQuery,
};
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;

/// Borrowed field values used when creating or updating a subscription.
#[derive(Debug)]
pub struct SubscriptionFields<'a> {
    /// Human-readable name of the subscription.
    pub subscription_name: Option<&'a str>,
    /// Free-text description of the subscription.
    pub description: Option<&'a str>,
    /// Validated entity selectors.
    pub entities: Option<&'a [EntitySelector<Expanded>]>,
    /// Attribute IRIs that trigger notifications when changed.
    pub watched_attributes: Option<&'a [AttributeIri]>,
    /// Events that trigger a notification (e.g., entityCreated).
    pub notification_trigger: Option<&'a [NotificationTrigger]>,
    /// Periodic notification interval in seconds.
    pub time_interval: Option<f64>,
    /// NGSI-LD query expression for filtering entities.
    pub q: Option<&'a Filter<Expanded>>,
    /// Geo-spatial query.
    pub geo_q: Option<&'a GeoConstraint<Expanded>>,
    /// Scope query expression.
    pub scope_q: Option<&'a ScopeQuery>,
    /// Context source filter.
    pub csf: Option<&'a Filter<Expanded>>,
    /// The `datasetId` selectors of the Attribute instances notified
    /// (Table 5.2.12-1), `@none` naming the default instance.
    pub dataset_id: Option<&'a [DatasetSelector]>,
    /// Whether the subscription is currently active.
    pub is_active: bool,
    /// Validated notification endpoint and format configuration.
    pub notification: Option<&'a NotificationParams>,
    /// Timestamp after which the subscription expires.
    pub expires_at: Option<DateTime<Utc>>,
    /// Minimum interval in seconds between consecutive notifications.
    pub throttling: Option<f64>,
    /// Temporal query specification.
    pub temporal_q: Option<&'a TemporalQuery>,
    /// Expanded attribute names whose `q` operands were coerced through the
    /// `@context` (Table 5.2.12-1 `expandValues`).
    pub expand_values: Option<&'a [AttributeIri]>,
    /// Expanded attribute names whose `q` object keys were expanded while
    /// their values were left uninterpreted (Table 5.2.12-1 `jsonKeys`).
    pub json_keys: Option<&'a [AttributeIri]>,
    /// The clause 4.15 language filter notifications are reduced by.
    pub lang: Option<&'a LanguageFilter>,
    /// JSON-LD context URI associated with the subscription.
    pub jsonld_context: Option<&'a IriBuf>,
    /// When true, subscription only matches locally stored entities (clause 5.5.13).
    pub local_only: bool,
    /// Whether entities are assumed split across sources (clause 5.2.12
    /// `splitEntities`); `None` defers to the deployment default.
    pub split_entities: Option<bool>,
    /// The NGSI-LD version a notification's Entities are amended to conform to
    /// (Table 5.2.12-1 `ngsildConformance`); `None` amends nothing.
    pub ngsild_conformance: Option<SpecVersion>,
}

/// The members of a subscription request that decide its status.
#[derive(Debug)]
pub struct StatusUpdateFields {
    /// New active/paused flag, if provided in the request.
    pub is_active: Option<bool>,
    /// New expiration timestamp, if provided in the request.
    pub expires_at: Option<DateTime<Utc>>,
}
