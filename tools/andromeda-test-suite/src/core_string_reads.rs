//! An Entity holding the Strings of the Core terms with no type mapping, and where each read answers them.
//!
//! The Core `@context` defines `unitCode`, `scope` and `value` with no type mapping and sets no default language, so
//! under a `@context` with a default `@language` or `@direction`, JSON-LD 1.1 API section 6.3.2 compacts each such
//! String as a value object. The probe holds them all: a `unitCode` on a Property, a `GeoProperty` and a
//! `ListProperty` and a `scope` of two Scopes, beside the Attributes the `@index`, `@nest` and coordinates routes of
//! [`json_literal_contexts`](crate::json_literal_contexts) name. It also holds a `GeoProperty` whose value is written
//! as the clause 4.7.2 string, which is no String but one spelling of the geometry, so every read answers it as the
//! geometry object, never as a value object. A String is written bare or as a value object, and each answer is read
//! as received, because the typed model reads a `unitCode` as a code, keeps no place for the form a String is written
//! in, and reads a geometry string as the geometry it encodes.

use crate::{
    body_json::json_equals,
    broker::BrokerClient,
    json_literal_probes::{OBSERVED_AT, Probe},
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::{matcher::MatcherResult, prelude::*};
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{
        DateTime,
        Entity,
        GeoProperty,
        Lossless,
        Property,
        RawJson,
        geometry::{Position, Shape},
    },
};

/// The clause 4.7.2 string of the probe's geometry string.
pub const POINT_TEXT: &str = r#"{"type":"Point","coordinates":[13.4,52.5]}"#;

/// The geometry object [`POINT_TEXT`] encodes, which every read answers for it.
#[must_use]
pub fn point_object() -> sonic_rs::Value {
    sonic_rs::json!({"type": "Point", "coordinates": [13.4, 52.5]})
}

/// The two Scopes of the probe.
pub const SCOPES: [&str; 2] = ["/Madrid", "/Fleet"];

/// Where a String is held.
#[derive(Debug, Clone, Copy)]
pub enum CoreString<'a> {
    /// The `unitCode` of the Attribute `attribute`.
    UnitCode(&'a str),
    /// The Entity's `scope`.
    Scope,
    /// The `value` of the `GeoProperty` `attribute`, written as the clause 4.7.2 string.
    GeoValue(&'a str),
}

impl CoreString<'_> {
    /// The `JSONPath` at which an answer to `reading` holds the String, `None` for a read that answers no such member
    /// or that the probe does not read it in: `keyValues` and `temporalValues` keep no `unitCode` (clauses 4.5.4 and
    /// 4.5.9), and a temporal evolution holds the Scope as a history of its own (clause 4.5.6). The geometry the clause
    /// 4.7.2 string encodes is read in every representation, the temporal evolution included. Every Attribute of the
    /// probe carries `observedAt`, so the concise form keeps its `value` (clause 4.5.2.3).
    #[must_use]
    pub fn path(self, reading: Reading) -> Option<String> {
        let root = match reading.call {
            Call::Retrieve => "$",
            Call::Query | Call::QueryPosted => "$[0]",
        };
        match (self, reading.form) {
            (CoreString::UnitCode(attribute), Form::Normalized | Form::Concise) => Some(format!("{root}.{attribute}.unitCode")),
            (CoreString::UnitCode(attribute), Form::EvolutionNormalized) => Some(format!("{root}.{attribute}[0].unitCode")),
            (CoreString::Scope, Form::Normalized | Form::Concise | Form::KeyValues) => Some(format!("{root}.scope")),
            (CoreString::GeoValue(attribute), Form::Normalized | Form::Concise) => Some(format!("{root}.{attribute}.value")),
            (CoreString::GeoValue(attribute), Form::KeyValues) => Some(format!("{root}.{attribute}")),
            (CoreString::GeoValue(attribute), Form::EvolutionNormalized) => Some(format!("{root}.{attribute}[0].value")),
            (CoreString::GeoValue(attribute), Form::EvolutionValues) => Some(format!("{root}.{attribute}.values[0][0]")),
            (CoreString::UnitCode(_), Form::KeyValues | Form::EvolutionValues) | (CoreString::Scope, Form::EvolutionNormalized | Form::EvolutionValues) => None,
        }
    }
}

/// The Attributes the probe holds its Strings under.
#[derive(Debug, Clone)]
pub struct CoreStringNames {
    /// The Property with a `unitCode`.
    pub property: String,
    /// The `GeoProperty` with a `unitCode`.
    pub geo_property: String,
    /// The `ListProperty` with a `unitCode`.
    pub list_property: String,
    /// The `GeoProperty` whose value is the clause 4.7.2 string.
    pub footprint: String,
}

impl CoreStringNames {
    /// The names of the probe of `namespace`.
    #[must_use]
    pub fn of(namespace: &Namespace, probe: &Probe) -> CoreStringNames {
        CoreStringNames {
            property: probe.attribute.clone(),
            geo_property: namespace.suffixed("area"),
            list_property: namespace.suffixed("readings"),
            footprint: namespace.suffixed("footprint"),
        }
    }

    /// Each `unitCode` of the probe beside the code it names.
    #[must_use]
    pub fn unit_codes(&self) -> [(CoreString<'_>, &'static str); 3] {
        [
            (CoreString::UnitCode(&self.property), "CEL"),
            (CoreString::UnitCode(&self.geo_property), "MTR"),
            (CoreString::UnitCode(&self.list_property), "CEL"),
        ]
    }
}

/// How the probe's Strings are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelling {
    /// Every String bare.
    Bare,
    /// Every String a value object, `{"@value": <string>}`.
    ValueObjects,
    /// Every String bare but the second Scope, a value object in the same array.
    MixedScope,
}

impl Spelling {
    /// The JSON of `text` written as this spelling writes a String; the second Scope of [`Spelling::MixedScope`] is
    /// written by [`Spelling::scope`].
    fn string(self, text: &str) -> sonic_rs::Value {
        match self {
            Spelling::Bare | Spelling::MixedScope => sonic_rs::json!(text),
            Spelling::ValueObjects => sonic_rs::json!({"@value": text}),
        }
    }

    /// The `scope` member as this spelling writes it.
    fn scope(self) -> sonic_rs::Value {
        let [first, second] = SCOPES;
        match self {
            Spelling::Bare => sonic_rs::json!([first, second]),
            Spelling::ValueObjects => sonic_rs::json!([{"@value": first}, {"@value": second}]),
            Spelling::MixedScope => sonic_rs::json!([first, {"@value": second}]),
        }
    }
}

/// Creates the probe on `broker`, through Create Entity, with its Strings written as `spelling` states and every
/// Attribute observed at the instant every temporal read's window holds, so the instance a Core write records is read
/// too (clause 4.3.1). The members holding a String are set on the document as written, because the typed model types
/// a `unitCode` as a code, a Scope as a path and a geometry as its shape.
///
/// # Errors
///
/// Fails when a member cannot be built or the request cannot be sent.
pub async fn create_core_strings(broker: &BrokerClient, namespace: &Namespace, probe: &Probe, spelling: Spelling) -> Result<CoreStringNames> {
    let names = CoreStringNames::of(namespace, probe);
    let observed = OBSERVED_AT.parse::<DateTime>()?;
    let point = || Position::try_new(13.4, 52.5).map(Shape::Point);
    let entity = Entity::builder()
        .id(probe.id.clone())
        .entity_type(probe.entity_type.clone())
        .property(namespace.suffixed("other").as_str(), Property::builder(1).observed_at(observed))
        .geo_property(namespace.suffixed("location").as_str(), GeoProperty::builder(point()?).observed_at(observed))
        .build()?;
    let written = |member: sonic_rs::Value| member.to_string().parse::<RawJson>();
    let geometry = sonic_rs::json!({"type": "Point", "coordinates": [13.4, 52.5]});
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized)
        .set_member("scope", &written(spelling.scope())?)
        .set_member(
            &names.property,
            &written(sonic_rs::json!({"type": "Property", "value": 21, "unitCode": spelling.string("CEL"), "observedAt": OBSERVED_AT}))?,
        )
        .set_member(
            &names.geo_property,
            &written(sonic_rs::json!({"type": "GeoProperty", "value": geometry, "unitCode": spelling.string("MTR"), "observedAt": OBSERVED_AT}))?,
        )
        .set_member(
            &names.list_property,
            &written(sonic_rs::json!({"type": "ListProperty", "valueList": [1, 2], "unitCode": spelling.string("CEL"), "observedAt": OBSERVED_AT}))?,
        )
        .set_member(
            &names.footprint,
            &written(sonic_rs::json!({"type": "GeoProperty", "value": spelling.string(POINT_TEXT), "observedAt": OBSERVED_AT}))?,
        );
    let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "Create Entity");
    Ok(names)
}

/// Reads `probe` through `client` with every read of [`Reading::ALL`] that answers `string`, and records a failure for
/// each answer that does not hold `expected` there; `label` names the context in the message.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_core_string(client: &BrokerClient, probe: &Probe, string: CoreString<'_>, expected: &sonic_rs::Value, label: &str) -> Result<()> {
    expect_core_string_in(client, probe, string, expected, label, Reading::ALL).await
}

/// Reads `probe` through `client` with every one of `readings` that answers `string`, and records a failure for each
/// answer that does not hold `expected` there; `label` names the context in the message.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_core_string_in(
    client: &BrokerClient,
    probe: &Probe,
    string: CoreString<'_>,
    expected: &sonic_rs::Value,
    label: &str,
    readings: impl IntoIterator<Item = Reading>,
) -> Result<()> {
    for reading in readings {
        let Some(path) = string.path(reading) else {
            continue;
        };
        let body = read(client, probe, reading).await?;
        expect_that!(
            matches!(json_equals(&path, expected.clone()).matches(&body), MatcherResult::Match),
            eq(true),
            "{label}, {reading:?}: {expected} is not at {path} in {}",
            String::from_utf8_lossy(&body)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        core_string_reads::CoreString,
        json_literal_reads::{Call, Form, Reading},
    };
    use googletest::prelude::*;

    #[gtest]
    fn a_unit_code_is_read_where_the_representation_keeps_it() {
        let normalized = Reading {
            call: Call::Query,
            form: Form::Normalized,
        };
        let key_values = Reading {
            call: Call::Retrieve,
            form: Form::KeyValues,
        };
        expect_that!(CoreString::UnitCode("a").path(normalized), some(eq("$[0].a.unitCode")));
        expect_that!(CoreString::UnitCode("a").path(key_values), none());
        expect_that!(CoreString::Scope.path(key_values), some(eq("$.scope")));
    }

    #[gtest]
    fn a_geometry_string_is_read_in_every_representation_the_temporal_evolution_included() {
        let concise = Reading {
            call: Call::Retrieve,
            form: Form::Concise,
        };
        expect_that!(CoreString::GeoValue("a").path(concise), some(eq("$.a.value")));
        let evolution = Reading {
            call: Call::Query,
            form: Form::EvolutionNormalized,
        };
        expect_that!(CoreString::GeoValue("a").path(evolution), some(eq("$[0].a[0].value")));
        let values = Reading {
            call: Call::Retrieve,
            form: Form::EvolutionValues,
        };
        expect_that!(CoreString::GeoValue("a").path(values), some(eq("$.a.values[0][0]")));
    }
}
