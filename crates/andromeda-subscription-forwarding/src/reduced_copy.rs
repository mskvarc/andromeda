//! Reducing a subscription to what one registration matches (clause 5.8.1.4).
//!
//! The copy placed at a context source watches only the entities and attributes
//! the registration declared and notifies this broker rather than the
//! subscriber. Its entity selectors are the subscription's intersected with
//! the registered entities, so no type or identifier outside the registration
//! reaches the source (clause 4.3.6.1). The `attributes`, `pick` and `omit` of
//! the notification member never travel with it: this broker narrows the
//! entities it re-assembles before delivering them (clause 5.8.6), and a
//! source that had already narrowed its part would leave nothing to
//! re-assemble from. The filters `q`, `geoQ` and `scopeQ` travel with it unless
//! entities may be split, because only then can no one source decide them, or
//! the source's version does not know one of them, and the `jsonKeys` that
//! says how the members of the `q` are read travels with the `q`. The values
//! `expandValues` names are expanded in the `q` the subscription stores, so the
//! copy carries no `expandValues`. The `q` and the `csf` are spelled in the
//! terms of the `@context` the copy is written under, from the expanded filter
//! the subscription stores: a context source expands them with that `@context`,
//! so each name reaches the IRI this broker matches, and a member that reads as
//! a language tag stays the tag. The context source filter `csf` goes as the
//! subscription holds it whatever the carriage: it decides no entity, only the
//! further sources the copy reaches from the source it is placed at (Table
//! 5.2.12-1), and clause 5.8.1.4 reduces no member but those. The `datasetId`
//! names only the values the registration lists, and every value it lists when
//! the subscription names none, since the source provides no other instance
//! (clause 4.3.6.1, Table 5.2.9-1); a registration listing none is sent the
//! subscription's own. A periodic copy watches nothing, since Table 5.2.12-1 gives
//! `watchedAttributes` no place beside `timeInterval`, so no member of it
//! narrows the Attributes its source notifies, and this broker keeps only the
//! Attributes the registration covers of what the source sends (clause
//! 4.3.6.1). A copy placed under a registration that sets `localOnly` is
//! `localOnly` itself: the registration calls for a local scope at its source,
//! and that member is the local scope of a subscription (clause 5.5.13).

use crate::{carried_filters::CarriedFilters, copy_members::CopyMember, receiver::ReceiverEndpoint};
use andromeda_federation::split_entities::SplitEntities;
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    clearable::Clearable,
    notification_request::NotificationRequest,
    registration::ContextSourceRegistration,
    registration_management::LocalScope,
    registration_matching::selector_reduction::reduced_selectors,
    subscription::{Subscription, SubscriptionType},
    subscription_request::SubscriptionRequest,
    written_subscription_terms::{WrittenSubscriptionTerms, WrittenTermsError},
};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    filter::{
        Filter,
        compaction::{compact_context_source_filter, compact_filter},
    },
    name_stage::Written,
};
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use andromeda_subscription::{error::SubscriptionError, subscription_invariant::SubscriptionInvariant};
use enumset::EnumSet;

/// Whether the copy keeps the filters of the original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterCarriage {
    /// Entities are complete at every source: the filters travel with the copy.
    Keep,
    /// Entities may be split: the filters are applied after re-assembly only.
    Strip,
}

impl FilterCarriage {
    /// The carriage clause 5.8.1.4 prescribes for a resolved `splitEntities`.
    #[must_use]
    pub const fn for_split(split_entities: SplitEntities) -> FilterCarriage {
        match split_entities {
            SplitEntities::Split => FilterCarriage::Strip,
            SplitEntities::Complete => FilterCarriage::Keep,
        }
    }
}

/// The attribute names a registration declares across every block, or `None`
/// when some block declares none (it then covers every attribute).
fn declared_attributes(registration: &ContextSourceRegistration) -> Option<Vec<&AttributeName>> {
    let mut declared = Vec::new();
    for block in &registration.coverage.information {
        let mut names = block.attribute_names().peekable();
        names.peek()?;
        declared.extend(names);
    }
    Some(declared)
}

/// Narrow a name list to the names the registration declares; `None` on
/// either side means "every attribute" and yields the other side unchanged.
fn narrow_names(names: Option<&[AttributeName]>, declared: Option<&[&AttributeName]>) -> Option<Vec<AttributeName>> {
    match (names, declared) {
        (None, None) => None,
        (None, Some(declared)) => Some(declared.iter().map(|name| (*name).clone()).collect()),
        (Some(names), None) => Some(names.to_vec()),
        (Some(names), Some(declared)) => Some(names.iter().filter(|name| declared.contains(name)).cloned().collect()),
    }
}

/// The `watchedAttributes` of the copy: the subscription's narrowed to the
/// names the registration declares, and none for a periodic subscription
/// (Table 5.2.12-1).
fn copy_watched_attributes(subscription: &Subscription, watched: Option<&[AttributeName]>, declared: Option<&[&AttributeName]>) -> Option<Vec<AttributeName>> {
    match subscription.delivery.time_interval {
        Some(_) => None,
        None => narrow_names(watched, declared),
    }
}

/// The `datasetId`s the copy placed at `registration`'s source names (clause
/// 4.3.6.1): the subscription's that the registration lists, in the
/// subscription's order, every one it lists when the subscription names none,
/// and the subscription's own when it lists none; `None` when that leaves no
/// value.
fn copy_dataset_ids(subscription: &Subscription, registration: &ContextSourceRegistration) -> Option<Vec<DatasetSelector>> {
    let named: Vec<DatasetSelector> = registration
        .coverage
        .dataset_overlap(subscription.filters.dataset_id.as_deref())
        .forwarded()
        .cloned()
        .collect();
    (!named.is_empty()).then_some(named)
}

/// The `localOnly` of the copy placed at `registration`'s source, which keeps the
/// source from passing the copy on (clause 5.5.13), and none where the source may.
fn copy_local_only(registration: &ContextSourceRegistration) -> Clearable<bool> {
    match registration.access.local_scope() {
        LocalScope::LocalOnly => Clearable::Set(true),
        LocalScope::Cascading => Clearable::Absent,
    }
}

/// The `q` of `subscription` spelled in the terms of `names`, when the copy carries it.
///
/// # Errors
///
/// Returns [`WrittenTermsError::Compaction`] when a guard type has no written name.
async fn copy_q(subscription: &Subscription, filters: CarriedFilters, names: &NameCompaction) -> Result<Option<Filter<Written>>, WrittenTermsError> {
    match subscription.filters.q.as_ref().filter(|_| filters.carries(CopyMember::Q)) {
        Some(q) => Ok(Some(compact_filter(q.clone(), names).await.map_err(Box::new)?)), // clone: compaction consumes the tree and the subscription keeps its own
        None => Ok(None),
    }
}

/// The `csf` of `subscription` spelled in the terms of `names`.
///
/// # Errors
///
/// As [`copy_q`].
async fn copy_csf(subscription: &Subscription, names: &NameCompaction) -> Result<Option<Filter<Written>>, WrittenTermsError> {
    match &subscription.filters.csf {
        Some(csf) => Ok(Some(
            compact_context_source_filter(csf.clone(), names).await.map_err(Box::new)?, // clone: compaction consumes the tree and the subscription keeps its own
        )),
        None => Ok(None),
    }
}

/// The reduced subscription placed at a context source.
#[derive(Debug, Clone)]
pub struct ReducedSubscription {
    /// The create body placed at the source, with expanded IRIs; the
    /// transport writes it, and an `application/json` body names no `@context`.
    pub request: SubscriptionRequest,
}

impl ReducedSubscription {
    /// Reduce `subscription` to what `registration` matches, notifying
    /// `receiver`, under the identifier `minted` and with the filters
    /// `filters` names. The names the copy carries
    /// are spelled as the absolute IRIs the subscription stores them as, but
    /// for the `q` and the `csf`, which are spelled in the terms of `names`,
    /// the compaction of the `@context` the copy is written under.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::Internal`] when a stored name has no
    /// written spelling, which the store never holds.
    pub async fn reduce(
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        receiver: &ReceiverEndpoint,
        minted: &Identifier,
        filters: CarriedFilters,
        names: &NameCompaction,
    ) -> Result<ReducedSubscription, SubscriptionError> {
        let terms = WrittenSubscriptionTerms::try_from(subscription).map_err(SubscriptionInvariant::from)?;
        let q = copy_q(subscription, filters, names).await.map_err(SubscriptionInvariant::from)?;
        let csf = copy_csf(subscription, names).await.map_err(SubscriptionInvariant::from)?;
        let selectors = reduced_selectors(terms.entities.as_deref(), &registration.coverage.information);
        let declared = declared_attributes(registration);

        // Clause 5.8.1.4: the notification member carries no `attributes`,
        // `pick` or `omit` whatever the carriage: the source sends its whole
        // part and this broker narrows the re-assembled entity. It keeps
        // `showChanges`: only the source holds the values its change replaced,
        // and the copy relays them (clause 5.8.6).
        let notification = NotificationRequest {
            format: Some(ResponseFormat::Normalized),
            endpoint: Some(receiver.notification_endpoint()),
            sys_attrs: subscription.notification.sys_attrs,
            show_changes: subscription.notification.show_changes,
            ..NotificationRequest::default()
        };

        Ok(ReducedSubscription {
            request: SubscriptionRequest {
                id: Some(minted.clone()),
                type_: Some(SubscriptionType),
                subscription_name: Clearable::from_option(subscription.subscription_name.clone()),
                description: Clearable::from_option(subscription.description.clone()),
                entities: Clearable::from_option(selectors.filter(|selectors| !selectors.is_empty())),
                watched_attributes: Clearable::from_option(copy_watched_attributes(subscription, terms.watched_attributes.as_deref(), declared.as_deref())),
                notification_trigger: Clearable::from_option(subscription.selection.notification_trigger.clone()),
                time_interval: Clearable::from_option(subscription.delivery.time_interval),
                q: Clearable::from_option(q),
                geo_q: Clearable::from_option(terms.geo_q.filter(|_| filters.carries(CopyMember::GeoQ))),
                json_keys: Clearable::from_option(terms.json_keys.filter(|_| filters.carries(CopyMember::JsonKeys))),
                scope_q: Clearable::from_option(subscription.filters.scope_q.as_ref().filter(|_| filters.carries(CopyMember::ScopeQ)).cloned()),
                csf: Clearable::from_option(csf),
                dataset_id: Clearable::from_option(copy_dataset_ids(subscription, registration)),
                notification: Some(notification),
                throttling: Clearable::from_option(subscription.delivery.throttling),
                expires_at: Clearable::from_option(subscription.lifecycle.standing.expires_at),
                local_only: copy_local_only(registration),
                ..SubscriptionRequest::default()
            },
        })
    }

    /// The same request as an update fragment for a copy whose source may hold
    /// `held`: everything but the identifier and type (clause 5.8.2.4), and an
    /// NGSI-LD Null, which deletes the member at the source (clause 5.5.8), for
    /// each member of `held` the copy is not given.
    ///
    /// The notification members the copy never carries are not sent as a Null.
    /// The selectors, `entities` and `watchedAttributes`, are deleted only while
    /// the fragment sets one of them, since a source left with neither would
    /// refuse the update (clause 5.2.12). A copy that becomes periodic is so
    /// sent `watchedAttributes` as the NGSI-LD Null beside its `timeInterval`,
    /// which clause 5.2.1 makes the removal of the member rather than a value of
    /// it.
    #[must_use]
    pub fn as_fragment(&self, held: EnumSet<CopyMember>) -> SubscriptionRequest {
        let given = self.request.clone(); // clone: the fragment is a second request, the reduced one is kept
        let selects = given.entities.as_set().is_some() || given.watched_attributes.as_set().is_some();
        let selectors = if selects { held } else { EnumSet::empty() };
        SubscriptionRequest {
            id: None,
            type_: None,
            subscription_name: deleting(given.subscription_name, CopyMember::SubscriptionName, held),
            description: deleting(given.description, CopyMember::Description, held),
            entities: deleting(given.entities, CopyMember::Entities, selectors),
            watched_attributes: deleting(given.watched_attributes, CopyMember::WatchedAttributes, selectors),
            notification_trigger: deleting(given.notification_trigger, CopyMember::NotificationTrigger, held),
            time_interval: deleting(given.time_interval, CopyMember::TimeInterval, held),
            q: deleting(given.q, CopyMember::Q, held),
            geo_q: deleting(given.geo_q, CopyMember::GeoQ, held),
            scope_q: deleting(given.scope_q, CopyMember::ScopeQ, held),
            json_keys: deleting(given.json_keys, CopyMember::JsonKeys, held),
            csf: deleting(given.csf, CopyMember::Csf, held),
            dataset_id: deleting(given.dataset_id, CopyMember::DatasetId, held),
            throttling: deleting(given.throttling, CopyMember::Throttling, held),
            expires_at: deleting(given.expires_at, CopyMember::ExpiresAt, held),
            local_only: deleting(given.local_only, CopyMember::LocalOnly, held),
            ..given
        }
    }
}

/// `given` as the fragment sends it: a member the copy is not given and its
/// source may hold becomes the NGSI-LD Null, and anything else is as the
/// reduction left it.
fn deleting<T>(given: Clearable<T>, member: CopyMember, held: EnumSet<CopyMember>) -> Clearable<T> {
    match given {
        Clearable::Absent if held.contains(member) => Clearable::NgsiLdNull,
        other @ (Clearable::Absent | Clearable::NgsiLdNull | Clearable::Set(_)) => other,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        carried_filters::CarriedFilters,
        copy_members::CopyMember,
        receiver::ReceiverEndpoint,
        reduced_copy::{FilterCarriage, ReducedSubscription},
    };
    use andromeda_federation::split_entities::SplitEntities;
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine, term_expansion::ContextualExpander};
    use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription, subscription_request::SubscriptionRequest};
    use andromeda_ngsi_ld_query::{
        filter::{Filter, expansion::expand_filter, json_key_attributes::JsonKeyAttributes},
        name_stage::Written,
    };
    use andromeda_subscription::error::SubscriptionError;
    use enumset::EnumSet;
    use futures::executor::block_on;
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, JsonValueTrait, Value, json};
    use url::Url;

    /// An engine that resolves only what is embedded, never the network.
    fn offline_engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    /// The compaction of `context`, which spells the filters of a copy written under it.
    fn names_in(context: &ContextSpec) -> NameCompaction {
        NameCompaction::new(block_on(offline_engine().compactor(context).processed_context()).expect("the context processes"))
    }

    /// The context whose body is `members`.
    fn context(members: &Value) -> ContextSpec {
        ContextSpec::from_body(JsonLiteral::admit(&members.to_string()).expect("an admissible literal"))
    }

    /// The copy of `subscription` at `registration`, spelled in `context`.
    fn reduced_in(
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        receiver: &ReceiverEndpoint,
        minted: &Identifier,
        carriage: FilterCarriage,
        context: &ContextSpec,
    ) -> Result<ReducedSubscription, SubscriptionError> {
        block_on(ReducedSubscription::reduce(
            subscription,
            registration,
            receiver,
            minted,
            CarriedFilters::at(registration, subscription, carriage).expect("a readable registration"),
            &names_in(context),
        ))
    }

    /// The copy of `subscription` at `registration`, spelled in the core context.
    fn reduced(
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        receiver: &ReceiverEndpoint,
        minted: &Identifier,
        carriage: FilterCarriage,
    ) -> Result<ReducedSubscription, SubscriptionError> {
        reduced_in(subscription, registration, receiver, minted, carriage, &ContextSpec::none())
    }

    /// The request as the document the source reads.
    fn written(request: &SubscriptionRequest) -> Value {
        sonic_rs::to_string(&request)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the request writes")
    }

    const EXPANDED_Q: &str = r#""https://example.org/speed">10"#;
    const VEHICLE: &str = "https://example.org/Vehicle";
    const SPEED: &str = "https://example.org/speed";
    const COLOUR: &str = "https://example.org/colour";

    /// The stored term tree of a projection member naming one attribute.
    fn stored_projection(name: &str) -> Value {
        json!([[{"name": name, "linked": []}]])
    }

    fn subscription() -> Subscription {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": VEHICLE}, {"type": "https://example.org/Building"}],
            "watchedAttributes": [SPEED, COLOUR],
            "q": EXPANDED_Q,
            "notification": {
                "attributes": [SPEED, COLOUR],
                "pick": stored_projection(SPEED),
                "format": "keyValues",
                "endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}
            },
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription")
    }

    fn registration(information: &Value) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:b",
            "type": "ContextSourceRegistration",
            "endpoint": "http://broker-b:1056",
            "information": information,
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    fn receiver() -> ReceiverEndpoint {
        ReceiverEndpoint::from_advertised(&Url::parse("http://broker-a:1056").expect("valid URL")).expect("receiver")
    }

    fn minted() -> Identifier {
        "urn:ngsi-ld:Subscription:forwarded-1".parse().expect("valid URI")
    }

    #[test]
    fn the_copy_is_narrowed_to_the_registration_and_notifies_this_broker() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]));
        let copy = reduced(&subscription(), &registration, &receiver(), &minted(), FilterCarriage::Keep).expect("the subscription is reducible");
        let document = written(&copy.request);
        pretty_assertions::assert_eq!(document["id"], json!("urn:ngsi-ld:Subscription:forwarded-1"));
        pretty_assertions::assert_eq!(document["entities"], json!([{"type": VEHICLE}]));
        pretty_assertions::assert_eq!(document["watchedAttributes"], json!([SPEED]));
        pretty_assertions::assert_eq!(document["q"], json!(EXPANDED_Q));
        pretty_assertions::assert_eq!(
            document["notification"]["endpoint"]["uri"],
            json!("http://broker-a:1056/ngsi-ld/andromeda/v1/notifications")
        );
        pretty_assertions::assert_eq!(document["notification"]["format"], json!("normalized"));
        assert!(document.get("@context").is_none());
    }

    /// The stored subscription of [`subscription`] whose `q` is `text`, read as the expanded filter it stores.
    fn subscription_with_q(text: &str) -> Subscription {
        let mut stored = subscription();
        stored.filters.q = Some(text.parse::<Filter<Written>>().expect("a filter").into_expanded().expect("an expanded filter"));
        stored
    }

    /// The `q` the copy of `stored` carries, spelled in `context`.
    fn forwarded_q(stored: &Subscription, context: &ContextSpec) -> String {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]));
        let copy = reduced_in(stored, &registration, &receiver(), &minted(), FilterCarriage::Keep, context).expect("the subscription is reducible");
        written(&copy.request)["q"].as_str().expect("the copy carries a q").to_owned()
    }

    const ADDRESS_IN_CITY: &str = r#""https://example.org/address"["https://schema.example/city"]=="Berlin""#;

    /// Clause 5.5.7: the member `city` was expanded with a client's `@context` to the IRI the broker matches.
    /// The source expands the copy with the `@context` the copy is written under, so the `q` is spelled in
    /// that context: `city` where the context defines it, and the IRI where it does not.
    #[test]
    fn a_trailing_member_expanded_from_a_term_is_forwarded_as_the_term_of_the_forwarding_context() {
        let under_city = context(&json!({"city": "https://schema.example/city"}));

        let text = forwarded_q(&subscription_with_q(ADDRESS_IN_CITY), &under_city);

        pretty_assertions::assert_eq!(text, r#""https://example.org/address"[city]=="Berlin""#);
        let engine = offline_engine();
        let prepared = engine.prepare_term_context(&under_city);
        let reexpanded = block_on(expand_filter(
            text.parse::<Filter<Written>>().expect("the forwarded text is a q"),
            &JsonKeyAttributes::default(),
            &ContextualExpander::new(&engine, &prepared),
        ))
        .expect("the names expand");
        pretty_assertions::assert_eq!(reexpanded.to_string(), ADDRESS_IN_CITY);
    }

    /// Without a term for the member in the forwarding context, the IRI travels, and an IRI expands to itself.
    #[test]
    fn a_trailing_member_no_term_abbreviates_is_forwarded_as_its_iri() {
        let text = forwarded_q(&subscription_with_q(ADDRESS_IN_CITY), &ContextSpec::none());

        pretty_assertions::assert_eq!(text, ADDRESS_IN_CITY);
    }

    /// Clause 4.9: a `LanguageProperty` target language is read as written, and the broker stores the member the
    /// default vocabulary expanded it to, so the copy is spelled `[en]` again.
    #[test]
    fn a_trailing_member_expanded_from_a_language_tag_is_forwarded_as_the_tag() {
        let stored = subscription_with_q(r#""https://example.org/name"["https://uri.etsi.org/ngsi-ld/default-context/en"]=="Door""#);

        let text = forwarded_q(&stored, &ContextSpec::none());

        pretty_assertions::assert_eq!(text, r#""https://example.org/name"[en]=="Door""#);
    }

    /// Clause 4.9: a Context Source Filter names the Context Source Properties of a registration, spelled
    /// in the forwarding context like the attributes of a `q`.
    #[test]
    fn the_forwarded_csf_is_spelled_in_the_forwarding_context() {
        let mut stored = subscription();
        stored.filters.csf =
            Some(r#""https://schema.example/tier"=="gold""#.parse::<Filter<Written>>().expect("a filter").into_expanded().expect("an expanded filter"));
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));

        let copy = reduced_in(
            &stored,
            &registration,
            &receiver(),
            &minted(),
            FilterCarriage::Keep,
            &context(&json!({"tier": "https://schema.example/tier"})),
        )
        .expect("the subscription is reducible");

        pretty_assertions::assert_eq!(written(&copy.request)["csf"], json!(r#"tier=="gold""#));
    }

    /// A subscription selecting the given entity selectors and nothing else.
    fn subscription_selecting(entities: &Value) -> Subscription {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": entities,
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription")
    }

    /// Clause 5.12: a selector pattern matching the registered `id` selects it,
    /// and the copy names that `id` alone (clause 4.3.6.1).
    #[test]
    fn a_selector_by_pattern_reaches_the_source_as_the_registered_id_it_matches() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]}]));
        let selecting = subscription_selecting(&json!([
            {"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:.*"},
            {"type": VEHICLE, "idPattern": "urn:ngsi-ld:Building:.*"}
        ]));
        let document = written(
            &reduced(&selecting, &registration, &receiver(), &minted(), FilterCarriage::Keep)
                .expect("the subscription is reducible")
                .request,
        );
        pretty_assertions::assert_eq!(document["entities"], json!([{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]));
    }

    /// Clause 5.2.8: the registered `id` decides, so a wide pattern beside it
    /// does not make the block cover another identifier.
    #[test]
    fn a_selector_by_id_is_dropped_for_a_block_registering_another_id_beside_a_wide_pattern() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7", "idPattern": ".*"}]}]));
        let selecting = subscription_selecting(&json!([
            {"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:1"},
            {"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}
        ]));
        let document = written(
            &reduced(&selecting, &registration, &receiver(), &minted(), FilterCarriage::Keep)
                .expect("the subscription is reducible")
                .request,
        );
        pretty_assertions::assert_eq!(document["entities"], json!([{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]));
    }

    #[test]
    fn split_entities_strip_the_filters() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let copy = reduced(&subscription(), &registration, &receiver(), &minted(), FilterCarriage::Strip).expect("the subscription is reducible");
        let document = written(&copy.request);
        assert!(document.get("q").is_none());
        // A registration declaring no attribute covers every watched one.
        pretty_assertions::assert_eq!(document["watchedAttributes"], json!([SPEED, COLOUR]));
    }

    /// A subscription asking for `showChanges` as `show_changes` says.
    fn subscription_showing_changes(show_changes: Option<bool>) -> Subscription {
        let mut notification = json!({"endpoint": {"uri": "http://subscriber.example.org/notify"}});
        if let (Some(target), Some(show_changes)) = (notification.as_object_mut(), show_changes) {
            target.insert("showChanges", json!(show_changes));
        }
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": VEHICLE}],
            "notification": notification,
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription")
    }

    /// Clause 5.8.1.4 removes only `attributes`, `pick` and `omit` from the
    /// copy's notification member, so `showChanges` travels with it, on the
    /// copy and on every update fragment, whatever the carriage; a local
    /// subscription that stops asking for it sends a member without it.
    #[test]
    fn the_copy_keeps_show_changes() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let copy =
                reduced(&subscription_showing_changes(Some(true)), &registration, &receiver(), &minted(), carriage).expect("the subscription is reducible");
            pretty_assertions::assert_eq!(written(&copy.request)["notification"]["showChanges"], json!(true), "{carriage:?}");
            let fragment = written(&copy.as_fragment(EnumSet::empty()));
            pretty_assertions::assert_eq!(fragment["notification"]["showChanges"], json!(true), "{carriage:?}");
        }
        for show_changes in [None, Some(false)] {
            let copy = reduced(
                &subscription_showing_changes(show_changes),
                &registration,
                &receiver(),
                &minted(),
                FilterCarriage::Keep,
            )
            .expect("the subscription is reducible");
            let document = written(&copy.request);
            assert_ne!(document["notification"].get("showChanges"), Some(&json!(true)), "{show_changes:?}: {document}");
        }
    }

    /// Clause 5.8.1.4: `q`, `geoQ` and `scopeQ` travel only when entities are
    /// complete at every source, while the notification's `attributes`,
    /// `pick` and `omit` never travel, whatever the carriage and whichever
    /// of the three the subscription set.
    #[test]
    fn the_reduce_matrix_keeps_filters_by_carriage_and_never_the_projection_members() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]));
        let projections = [
            json!({"attributes": [SPEED, COLOUR]}),
            json!({"pick": stored_projection(SPEED)}),
            json!({"omit": stored_projection(COLOUR)}),
            json!({"attributes": [SPEED], "pick": stored_projection(SPEED), "omit": stored_projection(COLOUR)}),
            json!({}),
        ];
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            for projection in &projections {
                let mut notification = json!({"endpoint": {"uri": "http://subscriber.example.org/notify"}});
                if let (Some(target), Some(members)) = (notification.as_object_mut(), projection.as_object()) {
                    for (key, value) in members {
                        target.insert(key, value.clone());
                    }
                }
                let subscription: Subscription = sonic_rs::from_value(&json!({
                    "id": "urn:ngsi-ld:Subscription:local",
                    "type": "Subscription",
                    "entities": [{"type": VEHICLE}],
                    "q": EXPANDED_Q,
                    "scopeQ": "/Madrid",
                    "notification": notification,
                    "status": "active",
                    "createdAt": "2024-01-01T00:00:00Z",
                    "modifiedAt": "2024-01-01T00:00:00Z"
                }))
                .expect("valid subscription");

                let document = written(
                    &reduced(&subscription, &registration, &receiver(), &minted(), carriage)
                        .expect("the subscription is reducible")
                        .request,
                );

                for member in ["attributes", "pick", "omit"] {
                    assert!(
                        document["notification"].get(member).is_none(),
                        "{member} must never travel under {carriage:?} with {projection}: {document}"
                    );
                }
                let filters_travel = carriage == FilterCarriage::Keep;
                pretty_assertions::assert_eq!(document.get("q").is_some(), filters_travel, "q under {carriage:?}: {document}");
                pretty_assertions::assert_eq!(document.get("scopeQ").is_some(), filters_travel, "scopeQ under {carriage:?}: {document}");
            }
        }
    }

    /// The `csf` of the subscriptions below, as the store holds it, its
    /// property term expanded.
    const GOLD_TIER: &str = r#""https://uri.etsi.org/ngsi-ld/default-context/tier"=="gold""#;
    /// [`GOLD_TIER`] as the copy carries it: the core context a copy without a `jsonldContext` is written under abbreviates `tier`.
    const GOLD_TIER_FORWARDED: &str = r#"tier=="gold""#;

    /// A subscription of vehicles with the context source filter `csf`, when
    /// there is one.
    fn subscription_filtering_sources(csf: Option<&str>) -> Subscription {
        let mut document = json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": VEHICLE}],
            "q": EXPANDED_Q,
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(csf)) = (document.as_object_mut(), csf) {
            target.insert("csf", json!(csf));
        }
        sonic_rs::from_value(&document).expect("valid subscription")
    }

    /// Clause 5.8.1.4 reduces the copy by `q`, `geoQ`, `scopeQ` and the
    /// notification's projection alone, and `csf` decides no entity (Table
    /// 5.2.12-1), so it travels with the copy and with every update fragment
    /// spelled in the `@context` the copy is written under, under split entities and without.
    #[test]
    fn the_copy_keeps_the_context_source_filter_whatever_the_carriage() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let local = subscription_filtering_sources(Some(GOLD_TIER));
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let copy = reduced(&local, &registration, &receiver(), &minted(), carriage).expect("the subscription is reducible");
            pretty_assertions::assert_eq!(written(&copy.request)["csf"], json!(GOLD_TIER_FORWARDED), "{carriage:?}");
            let fragment = written(&copy.as_fragment(EnumSet::empty()));
            pretty_assertions::assert_eq!(fragment["csf"], json!(GOLD_TIER_FORWARDED), "{carriage:?}");
        }
        let unfiltered = written(
            &reduced(
                &subscription_filtering_sources(None),
                &registration,
                &receiver(),
                &minted(),
                FilterCarriage::Keep,
            )
            .expect("the subscription is reducible")
            .request,
        );
        assert!(unfiltered.get("csf").is_none(), "{unfiltered}");
    }

    /// Clauses 5.5.8 and 5.8.2.4: a `csf` the source holds and the subscription
    /// deleted reaches the copy as the NGSI-LD Null whatever the carriage, since
    /// the copy always carries it, and one the source never held is not named.
    #[test]
    fn a_deleted_context_source_filter_is_forwarded_as_the_ngsi_ld_null() {
        let local = subscription_filtering_sources(None);
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let deleted = fragment_after(&local, EnumSet::only(CopyMember::Csf), carriage);
            pretty_assertions::assert_eq!(deleted["csf"], json!("urn:ngsi-ld:null"), "{carriage:?}");
            let untouched = fragment_after(&local, EnumSet::empty(), carriage);
            assert!(untouched.get("csf").is_none(), "{carriage:?}: {untouched}");
        }
    }

    /// Clause 5.8.1.4: an update is reduced to what the registration matches
    /// as the copy is, so the fragment carries the narrowed selectors.
    #[test]
    fn the_update_fragment_carries_the_narrowed_selectors() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]}]));
        let fragment = written(
            &reduced(&subscription(), &registration, &receiver(), &minted(), FilterCarriage::Keep)
                .expect("the subscription is reducible")
                .as_fragment(EnumSet::empty()),
        );
        pretty_assertions::assert_eq!(fragment["entities"], json!([{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]));
    }

    const DATASET_A: &str = "urn:ngsi-ld:Dataset:a";
    const DATASET_B: &str = "urn:ngsi-ld:Dataset:b";
    const DEFAULT_INSTANCE: &str = "@none";

    /// A subscription of vehicles naming the `datasetId`s `named`, when it
    /// names any.
    fn subscription_naming(named: Option<&[&str]>) -> Subscription {
        let mut document = json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": VEHICLE}],
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(named)) = (document.as_object_mut(), named) {
            target.insert("datasetId", json!(named));
        }
        sonic_rs::from_value(&document).expect("valid subscription")
    }

    /// A registration of vehicles listing the `datasetId`s `listed`, when it
    /// lists any.
    fn registration_listing(listed: Option<&[&str]>) -> ContextSourceRegistration {
        let mut document = json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:b",
            "type": "ContextSourceRegistration",
            "endpoint": "http://broker-b:1056",
            "information": [{"entities": [{"type": VEHICLE}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(listed)) = (document.as_object_mut(), listed) {
            target.insert("datasetId", json!(listed));
        }
        sonic_rs::from_value(&document).expect("valid registration")
    }

    /// Clause 4.3.6.1 and Table 5.2.9-1: the copy names the subscription's
    /// `datasetId`s its registration lists, in the subscription's order, every
    /// listed one when the subscription names none, and the subscription's own
    /// when the registration lists none.
    #[test]
    fn the_copy_names_only_the_dataset_ids_its_registration_lists() {
        for (named, listed, carried) in [
            (
                Some(&[DATASET_B, DATASET_A][..]),
                Some(&[DATASET_A, DEFAULT_INSTANCE, DATASET_B][..]),
                Some(json!([DATASET_B, DATASET_A])),
            ),
            (Some(&[DATASET_A, DATASET_B][..]), Some(&[DATASET_A][..]), Some(json!([DATASET_A]))),
            (None, Some(&[DEFAULT_INSTANCE, DATASET_A][..]), Some(json!([DEFAULT_INSTANCE, DATASET_A]))),
            (Some(&[DATASET_A, DATASET_B][..]), None, Some(json!([DATASET_A, DATASET_B]))),
            (None, None, None),
        ] {
            for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
                let copy = reduced(&subscription_naming(named), &registration_listing(listed), &receiver(), &minted(), carriage)
                    .expect("the subscription is reducible");
                pretty_assertions::assert_eq!(
                    written(&copy.request).get("datasetId"),
                    carried.as_ref(),
                    "{named:?} against {listed:?} under {carriage:?}"
                );
            }
        }
    }

    /// The copy's `datasetId` follows the registration as well as the
    /// subscription, so an update states the values the copy names, and the
    /// NGSI-LD Null when it names none and the source holds the ones a
    /// registration that stops listing `datasetId`s gave it (clause 5.5.8).
    #[test]
    fn a_copy_that_no_longer_names_dataset_ids_deletes_the_ones_its_source_holds() {
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let narrowed = reduced(
                &subscription_naming(None),
                &registration_listing(Some(&[DATASET_A])),
                &receiver(),
                &minted(),
                carriage,
            )
            .expect("the subscription is reducible");
            let held = EnumSet::only(CopyMember::DatasetId);
            pretty_assertions::assert_eq!(written(&narrowed.as_fragment(held))["datasetId"], json!([DATASET_A]), "{carriage:?}");
            let unnarrowed =
                reduced(&subscription_naming(None), &registration_listing(None), &receiver(), &minted(), carriage).expect("the subscription is reducible");
            pretty_assertions::assert_eq!(written(&unnarrowed.as_fragment(held))["datasetId"], json!(["urn:ngsi-ld:null"]), "{carriage:?}");
            assert!(written(&unnarrowed.as_fragment(EnumSet::empty())).get("datasetId").is_none(), "{carriage:?}");
        }
    }

    #[test]
    fn the_update_fragment_drops_the_identifier_and_type() {
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let fragment = written(
            &reduced(&subscription(), &registration, &receiver(), &minted(), FilterCarriage::Keep)
                .expect("the subscription is reducible")
                .as_fragment(EnumSet::empty()),
        );
        assert!(fragment.get("id").is_none());
        assert!(fragment.get("type").is_none());
        assert!(fragment.get("entities").is_some());
    }

    /// The update of the copy of `local` at a registration of `information`,
    /// whose source holds `held`.
    fn fragment_under(information: &Value, local: &Subscription, held: EnumSet<CopyMember>, carriage: FilterCarriage) -> Value {
        written(
            &reduced(local, &registration(information), &receiver(), &minted(), carriage)
                .expect("the subscription is reducible")
                .as_fragment(held),
        )
    }

    /// The update of the copy of `local` at a registration of vehicles, whose
    /// source holds `held`.
    fn fragment_after(local: &Subscription, held: EnumSet<CopyMember>, carriage: FilterCarriage) -> Value {
        fragment_under(&json!([{"entities": [{"type": VEHICLE}]}]), local, held, carriage)
    }

    /// Registration information constraining neither the entities nor the
    /// attributes of a subscription naming none: one block registers no
    /// entity, the other no attribute.
    fn unconstraining_information() -> Value {
        json!([{"entities": [{"type": VEHICLE}]}, {"propertyNames": [SPEED]}])
    }

    /// Clauses 5.5.8 and 5.8.1.4: a member the source holds and the subscription
    /// lacks is sent as an NGSI-LD Null, and one the source does not hold, or
    /// the subscription sets, is not.
    #[test]
    fn a_member_the_source_holds_and_the_subscription_lacks_is_forwarded_as_the_ngsi_ld_null() {
        let mut local = subscription();
        local.lifecycle.standing.expires_at = None;
        local.description = None;
        local.delivery.throttling = Some(5.0);
        let held = CopyMember::ExpiresAt | CopyMember::Description | CopyMember::Throttling;
        let fragment = fragment_after(&local, held, FilterCarriage::Keep);
        pretty_assertions::assert_eq!(fragment["expiresAt"], json!("urn:ngsi-ld:null"));
        pretty_assertions::assert_eq!(fragment["description"], json!("urn:ngsi-ld:null"));
        pretty_assertions::assert_eq!(fragment["throttling"], json!(5));
        assert!(fragment.get("subscriptionName").is_none());
        assert!(fragment.get("notification").is_some());
    }

    /// Clause 5.8.1.4: a copy placed under split entities carries no `q`, so
    /// none is deleted there, and the projection members of the notification
    /// are never sent.
    #[test]
    fn a_member_the_copy_never_carried_is_not_deleted() {
        let mut local = subscription();
        local.filters.q = None;
        let stripped = fragment_after(&local, EnumSet::only(CopyMember::Entities), FilterCarriage::Strip);
        assert!(stripped.get("q").is_none());
        pretty_assertions::assert_eq!(stripped["notification"].get("attributes"), None);
        let kept = fragment_after(&local, EnumSet::only(CopyMember::Q), FilterCarriage::Keep);
        pretty_assertions::assert_eq!(kept["q"], json!("urn:ngsi-ld:null"));
    }

    /// Clause 5.8.1.4: once entities may be split, "the members q, geoQ and
    /// scopeQ shall be removed", and a copy placed before holds them, so the
    /// fragment deletes each one the source holds and names none it does not. An
    /// update that forbids the split sends them again.
    #[test]
    fn an_update_that_splits_entities_deletes_the_filters_of_the_copy() {
        let mut local = subscription();
        local.filters.scope_q = Some("/fleet".parse().expect("a scope query"));
        let split = fragment_after(&local, CopyMember::Q | CopyMember::ScopeQ, FilterCarriage::Strip);
        pretty_assertions::assert_eq!(split["q"], json!("urn:ngsi-ld:null"));
        pretty_assertions::assert_eq!(split["scopeQ"], json!("urn:ngsi-ld:null"));
        assert!(split.get("geoQ").is_none() && split.get("jsonKeys").is_none(), "{split}");

        let still_split = fragment_after(&local, EnumSet::empty(), FilterCarriage::Strip);
        assert!(still_split.get("q").is_none() && still_split.get("scopeQ").is_none(), "{still_split}");
        let complete = fragment_after(&local, EnumSet::empty(), FilterCarriage::Keep);
        pretty_assertions::assert_eq!(complete["q"], json!(EXPANDED_Q));
        pretty_assertions::assert_eq!(complete["scopeQ"], json!("/fleet"));
    }

    /// Table 5.2.12-1 `jsonKeys` with clause 4.9 EXAMPLE 11: the members of a
    /// `q` path into the attributes it names are raw JSON keys, which the
    /// source knows only when the copy names the attributes too. Without the
    /// `q` it says nothing, so split entities take it from the copy as well.
    #[test]
    fn the_json_keys_travel_with_the_q_they_qualify() {
        let mut local = subscription_with_q(r#""https://example.org/payload"[city]=="Berlin""#);
        local.filters.json_keys = Some(vec!["https://example.org/payload".parse().expect("an attribute IRI")]);
        let registration = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let copy = |carriage| {
            written(
                &reduced(&local, &registration, &receiver(), &minted(), carriage)
                    .expect("the subscription is reducible")
                    .request,
            )
        };
        pretty_assertions::assert_eq!(copy(FilterCarriage::Keep)["q"], json!(r#""https://example.org/payload"[city]=="Berlin""#));
        pretty_assertions::assert_eq!(copy(FilterCarriage::Keep)["jsonKeys"], json!("https://example.org/payload"));
        assert!(copy(FilterCarriage::Strip).get("jsonKeys").is_none());

        local.filters.json_keys = None;
        let deleted = fragment_after(&local, EnumSet::only(CopyMember::JsonKeys), FilterCarriage::Keep);
        pretty_assertions::assert_eq!(deleted["jsonKeys"], json!("urn:ngsi-ld:null"));
    }

    /// Clause 5.2.12: deleting `entities` is forwarded while the copy still
    /// watches attributes, and a selector is never deleted when the fragment
    /// would leave the source with neither.
    #[test]
    fn a_selector_is_deleted_only_while_the_other_remains() {
        let mut local = subscription();
        local.selection.entities = None;
        let held = CopyMember::Entities | CopyMember::WatchedAttributes;
        let with_watched = fragment_under(&unconstraining_information(), &local, held, FilterCarriage::Keep);
        pretty_assertions::assert_eq!(with_watched["entities"], json!(["urn:ngsi-ld:null"]));
        pretty_assertions::assert_eq!(with_watched["watchedAttributes"], json!([SPEED, COLOUR]));

        local.selection.watched_attributes = None;
        let neither = fragment_under(&unconstraining_information(), &local, held, FilterCarriage::Keep);
        assert!(neither.get("entities").is_none());
    }

    /// Clause 4.3.6.1: a subscription that deleted its selectors still reaches
    /// a source registered for one type with that type alone.
    #[test]
    fn a_deleted_selection_reaches_the_source_as_the_registered_entities() {
        let mut local = subscription();
        local.selection.entities = None;
        let fragment = fragment_after(&local, EnumSet::only(CopyMember::Entities), FilterCarriage::Keep);
        pretty_assertions::assert_eq!(fragment["entities"], json!([{"type": VEHICLE}]));
    }

    /// Clauses 5.5.8 and 5.8.1.4: the copy watches what the registration
    /// names while the subscription names nothing, so once the registration
    /// names no Attribute the update deletes `watchedAttributes` at the source
    /// and keeps the selectors, whatever the carriage.
    #[test]
    fn a_registration_that_stops_naming_attributes_deletes_the_watched_attributes_it_narrowed() {
        let local = subscription_selecting(&json!([{"type": VEHICLE}]));
        let held = CopyMember::Entities | CopyMember::WatchedAttributes;
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let narrowing = fragment_under(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]), &local, held, carriage);
            pretty_assertions::assert_eq!(narrowing["watchedAttributes"], json!([SPEED]), "{carriage:?}");
            let widened = fragment_after(&local, held, carriage);
            pretty_assertions::assert_eq!(widened["watchedAttributes"], json!(["urn:ngsi-ld:null"]), "{carriage:?}");
            pretty_assertions::assert_eq!(widened["entities"], json!([{"type": VEHICLE}]), "{carriage:?}");
        }
    }

    /// Clauses 5.5.8 and 5.8.1.4: the copy of a subscription naming no
    /// entities selects what the registration registers, so once the
    /// registration registers none the update deletes `entities` at the
    /// source and keeps the watched Attributes, whatever the carriage.
    #[test]
    fn a_registration_that_stops_naming_entities_deletes_the_selectors_it_narrowed() {
        let mut local = subscription();
        local.selection.entities = None;
        let held = CopyMember::Entities | CopyMember::WatchedAttributes;
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let narrowing = fragment_under(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]), &local, held, carriage);
            pretty_assertions::assert_eq!(narrowing["entities"], json!([{"type": VEHICLE}]), "{carriage:?}");
            let widened = fragment_under(&json!([{"propertyNames": [SPEED]}]), &local, held, carriage);
            pretty_assertions::assert_eq!(widened["entities"], json!(["urn:ngsi-ld:null"]), "{carriage:?}");
            pretty_assertions::assert_eq!(widened["watchedAttributes"], json!([SPEED]), "{carriage:?}");
        }
    }

    /// Table 5.2.12-1 gives `watchedAttributes` no place beside
    /// `timeInterval`, so the copy of a periodic subscription at a
    /// registration naming Attributes watches nothing, and the update of a copy
    /// that watched before states the member as the NGSI-LD Null, the removal of
    /// a member rather than a value of it (clause 5.2.1).
    #[test]
    fn a_periodic_copy_watches_no_attribute_beside_its_time_interval() {
        let mut periodic = subscription_selecting(&json!([{"type": VEHICLE}]));
        periodic.delivery.time_interval = Some(60.0);
        let naming = json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]);
        for carriage in [FilterCarriage::Keep, FilterCarriage::Strip] {
            let copy = written(
                &reduced(&periodic, &registration(&naming), &receiver(), &minted(), carriage)
                    .expect("the subscription is reducible")
                    .request,
            );
            pretty_assertions::assert_eq!(copy["timeInterval"], json!(60), "{carriage:?}");
            assert!(copy.get("watchedAttributes").is_none(), "{carriage:?}: {copy}");
            let fragment = fragment_under(&naming, &periodic, EnumSet::only(CopyMember::WatchedAttributes), carriage);
            pretty_assertions::assert_eq!(fragment["timeInterval"], json!(60), "{carriage:?}");
            pretty_assertions::assert_eq!(fragment["watchedAttributes"], json!(["urn:ngsi-ld:null"]), "{carriage:?}");
            pretty_assertions::assert_eq!(fragment["entities"], json!([{"type": VEHICLE}]), "{carriage:?}");
        }
    }

    #[test]
    fn a_registration_that_covers_none_of_the_selectors_yields_no_entities_member() {
        let registration = registration(&json!([{"entities": [{"type": "https://example.org/Sensor"}]}]));
        let document = written(
            &reduced(&subscription(), &registration, &receiver(), &minted(), FilterCarriage::Keep)
                .expect("the subscription is reducible")
                .request,
        );
        assert!(document.get("entities").is_none());
        pretty_assertions::assert_eq!(FilterCarriage::for_split(SplitEntities::Split), FilterCarriage::Strip);
        pretty_assertions::assert_eq!(FilterCarriage::for_split(SplitEntities::Complete), FilterCarriage::Keep);
    }
}
