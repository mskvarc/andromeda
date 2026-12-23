//! Spelling a reduced subscription in a registration's forwarding context
//! (clauses 4.3.6.6 and 5.8.1.4).
//!
//! The copy a source receives is the typed [`SubscriptionRequest`] the broker
//! reduced, so every name it carries is a typed value and is respelled as one:
//! the entity selectors' types, `watchedAttributes`, `notification.attributes`,
//! `q` with its `jsonKeys` and the geoquery's `geoproperty`. Every other member
//! holds no name and is unchanged; the reduced copy carries no `expandValues`.

use crate::{error::FederationError, forwarded_names::ForwardedNames};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{clearable::Clearable, subscription_request::SubscriptionRequest};

impl ForwardedNames<'_> {
    /// `request` with every name it carries spelled in the forwarding context.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`ForwardedNames::attr`], [`ForwardedNames::type_selection`],
    /// [`ForwardedNames::q`] and [`ForwardedNames::geoproperty`] when one of
    /// its names does not reword.
    pub(crate) async fn subscription(&self, request: &SubscriptionRequest) -> Result<SubscriptionRequest, FederationError> {
        let mut respelled = request.clone(); // clone: the forwarded copy is a second request, the reduced one is kept
        if let Some(selectors) = respelled.entities.as_set_mut() {
            for selector in selectors {
                selector.type_ = self.type_selection(&selector.type_).await?;
            }
        }
        if let Some(watched) = respelled.watched_attributes.as_set() {
            respelled.watched_attributes = Clearable::Set(self.attributes(watched).await?);
        }
        if let Some(notification) = respelled.notification.as_mut()
            && let Some(attributes) = notification.attributes.as_deref()
        {
            notification.attributes = Some(self.attributes(attributes).await?);
        }
        if let Some(expression) = respelled.q.as_set() {
            let json_keys = respelled.json_keys.as_set().map(Vec::as_slice);
            respelled.q = Clearable::Set(self.q(expression, json_keys).await?);
        }
        if let Some(json_keys) = respelled.json_keys.as_set() {
            respelled.json_keys = Clearable::Set(self.attributes(json_keys).await?);
        }
        if let Clearable::Set(geo) = &mut respelled.geo_q
            && let Some(property) = geo.geoproperty.as_ref()
        {
            geo.geoproperty = Some(self.geoproperty(property).await?);
        }
        Ok(respelled)
    }

    /// The attribute names `names` spelled in the forwarding context, in order.
    async fn attributes(&self, names: &[AttributeName]) -> Result<Vec<AttributeName>, FederationError> {
        let mut respelled = Vec::with_capacity(names.len());
        for name in names {
            respelled.push(self.attr(name).await?);
        }
        Ok(respelled)
    }
}

#[cfg(test)]
mod tests {
    use crate::{forwarded_names::ForwardedNames, forwarding_context::Rewording, term_resolver::TermResolver};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
    use sonic_rs::json;

    fn context(members: &sonic_rs::Value) -> ContextSpec {
        ContextSpec::from_body(JsonLiteral::admit(&members.to_string()).expect("an admissible literal"))
    }

    /// Every name of a reduced subscription is respelled from its typed
    /// members, and what holds no name is untouched.
    #[tokio::test]
    async fn a_subscription_is_spelled_from_its_typed_members() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let inbound = context(&json!({"speed": "https://example.org/speed", "Vehicle": "https://example.org/Vehicle", "brand": "https://example.org/brand"}));
        let naming = context(&json!({"velocity": "https://example.org/speed", "Car": "https://example.org/Vehicle"}));
        let resolver = TermResolver::new(&engine, &inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, &naming, Rewording::Reword)
            .await
            .expect("the forwarding context processes");
        let request: SubscriptionRequest = sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:forwarded-1",
            "type": "Subscription",
            "entities": [{"type": "Vehicle"}],
            "watchedAttributes": ["speed"],
            "q": "speed>10",
            "geoQ": {"geometry": "Point", "coordinates": [1, 2], "georel": "near;maxDistance==10", "geoproperty": "speed"},
            "notification": {"attributes": ["speed", "brand"], "endpoint": {"uri": "http://receiver.example.org/notify"}}
        }))
        .expect("a subscription request");

        let respelled = sonic_rs::to_string(&names.subscription(&request).await.expect("rewords"))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the request writes");

        pretty_assertions::assert_eq!(respelled["entities"][0]["type"], json!("Car"));
        pretty_assertions::assert_eq!(respelled["watchedAttributes"], json!(["velocity"]));
        pretty_assertions::assert_eq!(respelled["q"], json!("velocity>10"));
        pretty_assertions::assert_eq!(respelled["geoQ"]["geoproperty"], json!("velocity"));
        pretty_assertions::assert_eq!(respelled["notification"]["attributes"], json!(["velocity", "https://example.org/brand"]));
        pretty_assertions::assert_eq!(respelled["notification"]["endpoint"]["uri"], json!("http://receiver.example.org/notify"));
        pretty_assertions::assert_eq!(respelled["type"], json!("Subscription"));
    }

    /// With the forwarding context the inbound one, the copy travels as it is.
    #[tokio::test]
    async fn a_subscription_in_the_inbound_context_is_unchanged() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let inbound = context(&json!({"speed": "https://example.org/speed"}));
        let resolver = TermResolver::new(&engine, &inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, &inbound, Rewording::AsInbound)
            .await
            .expect("the forwarding context processes");
        let request: SubscriptionRequest = sonic_rs::from_value(&json!({"watchedAttributes": ["speed"], "q": "speed>10"})).expect("a request");
        let kept = sonic_rs::to_string(&names.subscription(&request).await.expect("keeps"))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the request writes");
        pretty_assertions::assert_eq!(kept, json!({"watchedAttributes": ["speed"], "q": "speed>10"}));
    }

    /// The `q` of a request forwarded under `naming`, its inbound context being `inbound`, as the document the source reads.
    async fn forwarded_q(inbound: &ContextSpec, naming: &ContextSpec, rewording: Rewording, q: &str) -> sonic_rs::Value {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let resolver = TermResolver::new(&engine, inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, naming, rewording)
            .await
            .expect("the forwarding context processes");
        let request: SubscriptionRequest = sonic_rs::from_value(&json!({ "q": q })).expect("a request");
        sonic_rs::to_string(&names.subscription(&request).await.expect("rewords"))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the request writes")["q"]
            .clone()
    }

    /// Clause 4.3.6.6: a copy written under the context it was spelled in travels as spelled, and one written under
    /// another context is expanded with the first and compacted with the second, so a trailing member
    /// reaches the source as the term the context it reads names, or as the IRI.
    #[tokio::test]
    async fn a_trailing_member_of_the_forwarded_q_is_spelled_in_the_context_the_copy_is_written_under() {
        let inbound = context(&json!({"city": "https://schema.example/city"}));
        let naming = context(&json!({"town": "https://schema.example/city"}));
        let q = r#""https://example.org/address"[city]=="Berlin""#;

        pretty_assertions::assert_eq!(
            forwarded_q(&inbound, &inbound, Rewording::AsInbound, q).await,
            json!(r#""https://example.org/address"[city]=="Berlin""#)
        );
        pretty_assertions::assert_eq!(
            forwarded_q(&inbound, &naming, Rewording::Reword, q).await,
            json!(r#""https://example.org/address"[town]=="Berlin""#)
        );
    }

    /// Table 5.2.12-1 `jsonKeys` with clause 4.9 EXAMPLE 11: a member of a path into an attribute `jsonKeys` names is a raw
    /// JSON key, which no context rewrites, while the attribute is spelled in the forwarding context in both members.
    #[tokio::test]
    async fn the_members_of_a_json_keys_attribute_stay_literal() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("engine builds");
        let inbound = context(&json!({"city": "https://schema.example/city"}));
        let naming = context(&json!({"town": "https://schema.example/city", "load": "https://example.org/payload"}));
        let resolver = TermResolver::new(&engine, &inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, &naming, Rewording::Reword)
            .await
            .expect("the forwarding context processes");
        let request: SubscriptionRequest =
            sonic_rs::from_value(&json!({"q": r#""https://example.org/payload"[city]=="Berlin""#, "jsonKeys": "https://example.org/payload"}))
                .expect("a request");
        let respelled = sonic_rs::to_string(&names.subscription(&request).await.expect("rewords"))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the request writes");
        pretty_assertions::assert_eq!(respelled, json!({"q": r#"load[city]=="Berlin""#, "jsonKeys": "load"}));
    }

    /// Clause 4.9: a member that reads as a `LanguageProperty` target language stays the tag in both paths.
    #[tokio::test]
    async fn a_language_tag_member_of_the_forwarded_q_stays_the_tag() {
        let inbound = ContextSpec::none();
        let naming = context(&json!({"town": "https://schema.example/city"}));
        let q = r#""https://example.org/name"[en]=="Door""#;

        pretty_assertions::assert_eq!(
            forwarded_q(&inbound, &inbound, Rewording::AsInbound, q).await,
            json!(r#""https://example.org/name"[en]=="Door""#)
        );
        pretty_assertions::assert_eq!(
            forwarded_q(&inbound, &naming, Rewording::Reword, q).await,
            json!(r#""https://example.org/name"[en]=="Door""#)
        );
    }
}
