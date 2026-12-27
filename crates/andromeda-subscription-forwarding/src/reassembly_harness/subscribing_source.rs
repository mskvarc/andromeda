//! A context source that answers every subscription placed at it, every update
//! and every deletion of one, accepting each unless told otherwise, registered for `Vehicle` and one attribute named by a user
//! term, which a placement of a reduced copy is read off.

use crate::reassembly_harness::default_iri;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, registration_management::LocalScope};
use andromeda_ngsi_ld_number::json_value::json_text::json_text;
use http::Method;
use sonic_rs::{Value, json};
use std::time::Duration;
use wiremock::{
    Mock,
    MockServer,
    Request,
    Respond,
    ResponseTemplate,
    matchers::{method, path, path_regex},
};

/// The attribute the source registers, as the user term `speed` of
/// `https://example.org/terms.jsonld` expands.
pub(crate) const SPEED: &str = "https://example.org/terms/speed";

/// A mock context source and the registration that points the broker at it.
pub(crate) struct SubscribingSource {
    /// The listening server.
    server: MockServer,
    /// The registration naming the server, as the registration store keeps it.
    registration: Value,
}

impl SubscribingSource {
    /// A source registered as `registration_id`, inclusive, advertising the
    /// creation and deletion of subscriptions for `Vehicle` and [`SPEED`], and
    /// accepting every update of one.
    pub(crate) async fn start(registration_id: &Identifier) -> SubscribingSource {
        SubscribingSource::start_answering(registration_id, ResponseTemplate::new(201)).await
    }

    /// The source [`SubscribingSource::start`] starts, answering a placed
    /// subscription with `placement`.
    pub(crate) async fn start_answering(registration_id: &Identifier, placement: impl Respond + 'static) -> SubscribingSource {
        SubscribingSource::start_with(registration_id, placement, ResponseTemplate::new(204)).await
    }

    /// The source [`SubscribingSource::start`] starts, answering an update of a
    /// subscription it holds with `update`.
    pub(crate) async fn start_updating(registration_id: &Identifier, update: impl Respond + 'static) -> SubscribingSource {
        SubscribingSource::start_with(registration_id, ResponseTemplate::new(201), update).await
    }

    /// The source [`SubscribingSource::start`] starts, answering a placed
    /// subscription with `placement` and an update of one with `update`.
    pub(crate) async fn start_with(registration_id: &Identifier, placement: impl Respond + 'static, update: impl Respond + 'static) -> SubscribingSource {
        SubscribingSource::start_scripted(registration_id, placement, update, ResponseTemplate::new(204)).await
    }

    /// The source [`SubscribingSource::start`] starts, answering a placed
    /// subscription with `placement`, an update of one with `update` and a
    /// deletion of one with `deletion`.
    pub(crate) async fn start_scripted(
        registration_id: &Identifier,
        placement: impl Respond + 'static,
        update: impl Respond + 'static,
        deletion: impl Respond + 'static,
    ) -> SubscribingSource {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ngsi-ld/v1/subscriptions"))
            .respond_with(placement)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path_regex("^/ngsi-ld/v1/subscriptions/[^/]+$"))
            .respond_with(update)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path_regex("^/ngsi-ld/v1/subscriptions/[^/]+$"))
            .respond_with(deletion)
            .mount(&server)
            .await;
        let registration = json!({
            "id": registration_id.as_str(),
            "type": "ContextSourceRegistration",
            "endpoint": format!("{}/", server.uri()),
            "mode": "inclusive",
            "operations": ["createSubscription", "deleteSubscription"],
            "information": [{"entities": [{"type": default_iri("Vehicle")}], "propertyNames": [SPEED]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        SubscribingSource { server, registration }
    }

    /// The source with its registration advertising the update of
    /// subscriptions as well.
    pub(crate) fn advertising_updates(mut self) -> SubscribingSource {
        self.registration["operations"] = json!(["createSubscription", "updateSubscription", "deleteSubscription"]);
        self
    }

    /// The registration as the registration store keeps it, advertising
    /// `operations` alone.
    pub(crate) fn stored_offering(&self, operations: &[&str]) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["operations"] = json!(operations);
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, naming its source
    /// by the `contextSourceAlias` `alias`.
    pub(crate) fn stored_aliased(&self, alias: &str) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["contextSourceAlias"] = json!(alias);
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// Where a broker at the source's address takes the notifications of the
    /// copies it placed.
    pub(crate) fn receiver(&self) -> String {
        format!("{}/ngsi-ld/andromeda/v1/notifications", self.server.uri())
    }

    /// The registration as the registration store keeps it, its entity type
    /// expanded.
    pub(crate) fn stored(&self) -> ContextSourceRegistration {
        sonic_rs::from_value(&self.registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, with the Context
    /// Source Property `tier` holding `tier` under the name the default
    /// context expands it to (clause 4.9).
    pub(crate) fn stored_in_tier(&self, tier: &str) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration[default_iri("tier")] = json!({"type": "Property", "value": tier});
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, with a
    /// `management.timeout` of `timeout` (clause 5.2.34).
    pub(crate) fn stored_timing_out_after(&self, timeout: Duration) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["management"] = json!({"timeout": timeout.as_millis()});
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, with a `management`
    /// that sets `localOnly` to what `scope` is (clause 5.2.34).
    pub(crate) fn stored_scoped(&self, scope: LocalScope) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["management"] = json!({"localOnly": bool::from(scope)});
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, under the
    /// identifier `id`, so one source stands behind several registrations.
    pub(crate) fn stored_under(&self, id: &Identifier) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["id"] = json!(id.as_str());
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, declaring the
    /// `ngsildConformance` `version` in its `contextSourceInfo` (clause
    /// 4.3.6.6).
    pub(crate) fn stored_conforming_to(&self, version: &str) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["contextSourceInfo"] = json!([{"key": "ngsildConformance", "value": version}]);
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration with its endpoint moved to the discard port of the
    /// loopback address, where nothing listens, so a forward to it is refused
    /// before any request is written.
    pub(crate) fn stored_at_a_closed_port(&self) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["endpoint"] = json!("http://127.0.0.1:9/");
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it once it was made
    /// auxiliary, so its source takes no copy of a subscription.
    pub(crate) fn stored_as_auxiliary(&self) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["mode"] = json!("auxiliary");
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as the registration store keeps it, advertising the
    /// deletion of subscriptions but not their creation.
    pub(crate) fn stored_without_subscription_creation(&self) -> ContextSourceRegistration {
        let mut registration = self.registration.clone();
        registration["operations"] = json!(["deleteSubscription"]);
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// The registration as a companion notification writes it, compacted under
    /// the core context: the entity type is the term the default context
    /// expands, and the attribute no term of the core context names stays its
    /// full IRI.
    pub(crate) fn notified(&self) -> Value {
        let mut notified = self.registration.clone();
        notified["information"][0]["entities"][0]["type"] = json!("Vehicle");
        notified
    }

    /// The bodies of the subscriptions placed at the source, in the order
    /// they arrived.
    pub(crate) async fn placed(&self) -> Vec<Value> {
        self.received(Method::POST)
            .await
            .iter()
            .map(|request| json_text(&request.body).and_then(sonic_rs::from_str).expect("a placed subscription is JSON"))
            .collect()
    }

    /// The path and body of every update of a subscription the source
    /// received, in the order they arrived.
    pub(crate) async fn updated(&self) -> Vec<(String, Value)> {
        self.received(Method::PATCH)
            .await
            .iter()
            .map(|request| {
                (
                    request.url.path().to_owned(),
                    json_text(&request.body)
                        .and_then(sonic_rs::from_str)
                        .expect("an update of a subscription is JSON"),
                )
            })
            .collect()
    }

    /// The paths of the subscriptions deleted at the source, in the order
    /// the deletions arrived.
    pub(crate) async fn deleted(&self) -> Vec<String> {
        self.received(Method::DELETE)
            .await
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect()
    }

    /// The query string of each request the source received, in the order they
    /// arrived, `None` for one without.
    pub(crate) async fn queries(&self) -> Vec<Option<String>> {
        self.server
            .received_requests()
            .await
            .expect("the source records its requests")
            .iter()
            .map(|request| request.url.query().map(ToOwned::to_owned))
            .collect()
    }

    /// The `Via` header of each request of `method` the source received, in the
    /// order they arrived.
    pub(crate) async fn chains(&self, method: Method) -> Vec<String> {
        self.received(method)
            .await
            .iter()
            .map(|request| request.headers["via"].to_str().expect("a readable chain").to_owned())
            .collect()
    }

    /// The requests of `method` the source received.
    async fn received(&self, method: Method) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("the source records its requests")
            .into_iter()
            .filter(|request| request.method == method)
            .collect()
    }
}
