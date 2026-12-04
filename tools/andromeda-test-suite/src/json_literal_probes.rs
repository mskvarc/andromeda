//! Entities that carry one JSON literal, written with a history instance so Retrieve and Query Temporal Evolution
//! read the same literal as Retrieve and Query Entities.
//!
//! Each Entity also carries a Property named like the term the `@index` and `@nest` routes of
//! [`json_literal_contexts`](crate::json_literal_contexts) give a container, and a `GeoProperty`, because the walk hands
//! an Entity to the processor only when a term it selects for one of the Entity's members is such a term (clause
//! 5.5.7).

use crate::{broker::BrokerClient, namespace::Namespace, outcome::Upserted, raw_temporal, value::from_json};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{
    DateTime,
    EntityId,
    EntityTypeName,
    GeoProperty,
    JsonProperty,
    Property,
    RawJson,
    Value,
    evolution::TemporalEntity,
    geometry::{Position, Shape},
};

/// The instant of the one instance every probe holds.
const OBSERVED_AT: &str = "2022-08-09T18:25:02Z";

/// What the probe's literal Attribute holds.
enum Payload {
    /// A `JsonProperty` with this `json`.
    Json(RawJson),
    /// A Property with this value.
    Value(Value),
}

/// One Entity of a test, alone in its type, so a query by type answers it and nothing else.
#[derive(Debug, Clone)]
pub struct Probe {
    /// The Entity's identifier.
    pub id: EntityId,
    /// The Entity's type.
    pub entity_type: EntityTypeName,
    /// The Attribute that holds the literal.
    pub attribute: String,
    /// The type as written in a body.
    type_text: String,
    /// The Attribute that a `@index` or `@nest` term names.
    other: String,
    /// The `GeoProperty` that a coordinates term applies to.
    location: String,
}

impl Probe {
    /// The probe numbered `index` of the namespace.
    ///
    /// # Errors
    ///
    /// Fails when the namespace cannot name the Entity.
    pub fn numbered(namespace: &Namespace, index: usize) -> Result<Probe> {
        let type_text = namespace.suffixed(&format!("Probe{index}"));
        Ok(Probe {
            id: namespace.urn("Probe", index)?,
            entity_type: type_text.parse::<EntityTypeName>()?,
            attribute: namespace.suffixed("literal"),
            type_text,
            other: namespace.suffixed("other"),
            location: namespace.suffixed("location"),
        })
    }

    /// Creates the probe on `broker` through Create or Update Temporal Evolution, with `payload` as the literal
    /// Attribute.
    async fn create(&self, broker: &BrokerClient, payload: Payload) -> Result<()> {
        let observed = OBSERVED_AT.parse::<DateTime>()?;
        let beside = TemporalEntity::builder()
            .id(self.id.clone())
            .entity_type(self.entity_type.clone())
            .property(self.other.as_str(), Property::builder(1).observed_at(observed))
            .geo_property(
                self.location.as_str(),
                GeoProperty::builder(Shape::Point(Position::try_new(13.4, 52.5)?)).observed_at(observed),
            );
        let evolution = match payload {
            Payload::Json(json) => beside
                .json_property(self.attribute.as_str(), JsonProperty::builder(json).observed_at(observed))
                .build()?,
            Payload::Value(value) => beside
                .property(self.attribute.as_str(), Property::builder(value).observed_at(observed))
                .build()?,
        };
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
        Ok(())
    }
}

/// Creates the probe on `broker` with `json` as the `json` of a `JsonProperty`.
///
/// # Errors
///
/// Fails when `json` is not JSON or the broker refuses the Entity.
pub async fn create_json_property(broker: &BrokerClient, probe: &Probe, json: &str) -> Result<()> {
    probe.create(broker, Payload::Json(json.parse::<RawJson>()?)).await
}

/// Creates the probe on `broker`, a client naming the `@context` that defines `settings`, with a Property whose value
/// is `{"settings": <member>}`.
///
/// # Errors
///
/// Fails when `member` is not JSON or the broker refuses the Entity.
pub async fn create_member(broker: &BrokerClient, probe: &Probe, member: &str) -> Result<()> {
    let literal = serde_json::from_str::<serde_json::Value>(member)?;
    let value = from_json(&serde_json::json!({ "settings": literal })).or_fail()?;
    probe.create(broker, Payload::Value(value)).await
}

/// Creates the probe on `broker` with a Property whose value is the value object `{"@type": "@json", "@value":
/// <literal>}`, sent as written because the typed model reads a value object into a typed value.
///
/// # Errors
///
/// Fails when the broker does not answer 201.
pub async fn create_has_value(broker: &BrokerClient, probe: &Probe, literal: &str) -> Result<()> {
    let Probe {
        id,
        type_text,
        attribute,
        other,
        location,
        ..
    } = probe;
    let body = format!(
        r#"{{"id": "{id}", "type": "{type_text}",
        "{attribute}": [{{"type": "Property", "value": {{"@type": "@json", "@value": {literal}}}, "observedAt": "{OBSERVED_AT}"}}],
        "{other}": [{{"type": "Property", "value": 1, "observedAt": "{OBSERVED_AT}"}}],
        "{location}": [{{"type": "GeoProperty", "value": {{"type": "Point", "coordinates": [13.4, 52.5]}}, "observedAt": "{OBSERVED_AT}"}}]}}"#
    );
    let created = raw_temporal::create(broker, &body).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    Ok(())
}
