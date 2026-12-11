//! Entities that carry one JSON literal, written with a history instance so Retrieve and Query Temporal Evolution
//! read the same literal as Retrieve and Query Entities: through the Temporal API, or through a Core API write, which
//! records the instance it writes in the temporal evolution (clause 4.3.1).
//!
//! An Entity written through the Temporal API also carries a Property named like the term the `@index` and `@nest`
//! routes of [`json_literal_contexts`](crate::json_literal_contexts) give a container, and a `GeoProperty`, because the
//! walk hands an Entity to the processor only when a term it selects for one of the Entity's members is such a term
//! (clause 5.5.7). One written through the Core API carries its literal Attribute alone, so it is read under the Core
//! route and the walk route.

use crate::{
    broker::BrokerClient,
    namespace::Namespace,
    outcome::{Done, Upserted},
    problem::answered,
    raw_temporal,
    value::from_json,
    written_value::{object_of, written_value},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        operation::{AppendAttributes, CreateEntity, UpdateAttributes},
    },
    model::{
        DateTime,
        Entity,
        EntityFragment,
        EntityId,
        EntityTypeName,
        GeoProperty,
        Input,
        JsonProperty,
        Lossless,
        Property,
        RawJson,
        Value,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
};

/// The instant of the one instance every probe holds, inside the window of every temporal read of
/// [`json_literal_reads`](crate::json_literal_reads).
pub(crate) const OBSERVED_AT: &str = "2022-08-09T18:25:02Z";

/// An instant before the window of every temporal read of [`json_literal_reads`](crate::json_literal_reads), for an
/// instance a later write replaces.
const BEFORE_EVERY_WINDOW: &str = "1999-01-01T00:00:00Z";

/// The Core API write that gives the probe its literal Attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreWrite {
    /// Create Entity with the Attribute (clause 5.6.1).
    Create,
    /// Create Entity without the Attribute, then Append Entity Attributes with it (clause 5.6.3).
    Append,
    /// Create Entity with the Attribute holding `0`, observed before every read's window, then Update Entity Attributes
    /// with it (clause 5.6.2).
    Update,
}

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

    /// The probe as Create Entity writes it, holding its literal Attribute as the plain `0` observed at `earlier` when
    /// an instant is given.
    fn entity(&self, earlier: Option<DateTime>) -> Result<Entity<Input>> {
        let entity = Entity::builder().id(self.id.clone()).entity_type(self.entity_type.clone());
        Ok(match earlier {
            Some(observed) => entity.property(self.attribute.as_str(), Property::builder(0).observed_at(observed)).build()?,
            None => entity.build()?,
        })
    }
}

/// Writes the probe on `broker` through the Core API write `write`, with a Property whose `value` member is `value`,
/// observed at the instant every read's window holds. The Entity and the Fragment are built by the typed model and the
/// literal Attribute is set on them as written, because the typed model reads a value object into a typed value.
///
/// # Errors
///
/// Fails when `value` is not JSON, or when a request cannot be sent or a write the literal does not carry is refused.
pub async fn write_core_value(broker: &BrokerClient, probe: &Probe, write: CoreWrite, value: &str) -> Result<()> {
    let literal = format!(r#"{{"type": "Property", "value": {value}, "observedAt": "{OBSERVED_AT}"}}"#).parse::<RawJson>()?;
    let fragment = EntityFragment::builder().build()?;
    let fragment_document = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member(&probe.attribute, &literal);
    match write {
        CoreWrite::Create => {
            let entity = probe.entity(None)?;
            let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(&probe.attribute, &literal);
            let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
            expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "Create Entity");
        }
        CoreWrite::Append => {
            broker.entities().create(&probe.entity(None)?).send().await?.done()?;
            let request = broker
                .unchecked(&AppendAttributes::builder().id(&probe.id).fragment(&fragment).build())?
                .document(&fragment_document);
            expect_that!(
                &broker.send_unchecked(request).await,
                answered(StatusCode::NO_CONTENT),
                "Append Entity Attributes"
            );
        }
        CoreWrite::Update => {
            broker
                .entities()
                .create(&probe.entity(Some(BEFORE_EVERY_WINDOW.parse()?))?)
                .send()
                .await?
                .done()?;
            let request = broker
                .unchecked(&UpdateAttributes::builder().id(&probe.id).fragment(&fragment).build())?
                .document(&fragment_document);
            expect_that!(
                &broker.send_unchecked(request).await,
                answered(StatusCode::NO_CONTENT),
                "Update Entity Attributes"
            );
        }
    }
    Ok(())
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
    let literal = written_value(member.as_bytes())?;
    let value = from_json(&object_of([("settings", literal)])).or_fail()?;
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

#[cfg(test)]
mod tests {
    use crate::{
        json_literal_probes::{BEFORE_EVERY_WINDOW, OBSERVED_AT},
        json_literal_reads::WINDOW_START,
    };
    use chrono::DateTime;
    use googletest::prelude::*;

    /// `CoreWrite::Update` replaces an instance observed before every temporal read's window with the probe's own,
    /// so the window holds the replacing instance alone only while it opens between the two.
    #[gtest]
    fn the_replaced_instance_falls_before_every_window_and_the_probe_instance_inside_it() -> Result<()> {
        let before = DateTime::parse_from_rfc3339(BEFORE_EVERY_WINDOW)?;
        let start = DateTime::parse_from_rfc3339(WINDOW_START)?;
        let observed = DateTime::parse_from_rfc3339(OBSERVED_AT)?;
        expect_that!(before, lt(start));
        verify_that!(start, lt(observed))
    }
}
