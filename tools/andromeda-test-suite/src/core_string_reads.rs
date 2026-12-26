//! An Entity holding the Strings of the Core terms with no type mapping, and where each read answers them.
//!
//! The Core `@context` defines `unitCode`, `scope`, `entityIdSealed`, `value` and `valueList` with no type mapping and
//! sets no default language, so under a `@context` with a default `@language` or `@direction`, JSON-LD 1.1 API section
//! 6.3.2 would compact an untagged string under each as a value object. Tables 5.2.4-1 and 5.2.5-1 and clause 4.5.2.2
//! type `unitCode`, `scope` and `entityIdSealed` as Strings, so the broker answers each bare under any `@context`,
//! the Scopes of a temporal evolution's Scope history included (clause 4.5.6). A Property `value` and a `valueList`
//! item are data, which keep the value object that says the string is untagged.
//!
//! The probe holds them all but the seal: a `unitCode` on a Property, a `GeoProperty` and a `ListProperty`, a `scope`
//! of two Scopes, and a Property and a `ListProperty` holding untagged strings, beside the Attributes the `@index`,
//! `@nest` and coordinates routes of [`json_literal_contexts`](crate::json_literal_contexts) name. It also holds a
//! `GeoProperty` whose value is written as the clause 4.7.2 string, which is no String but one spelling of the
//! geometry, so every read answers it as the geometry object, never as a value object. The seal is held by an Entity of
//! its own, because the Core `ngsildproof` term carries a scoped context, which sends every Entity holding one through
//! the JSON-LD processor, and the probe's Strings are read on the term walk too. A String is written bare or as a value
//! object, and each answer is read as received, because the typed model reads a `unitCode` as a code, keeps no place
//! for the form a String is written in, and reads a geometry string as the geometry it encodes.

use crate::{
    body_json::json_equals,
    broker::BrokerClient,
    data_integrity_proof::proof_json,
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

/// The untagged string the probe's Property holds as its value.
pub const NOTE: &str = "plain";

/// The untagged strings the probe's `ListProperty` holds as its `valueList`.
pub const TAGS: [&str; 2] = ["a", "b"];

/// Where a String is held.
#[derive(Debug, Clone, Copy)]
pub enum CoreString<'a> {
    /// The `unitCode` of the Attribute `attribute`.
    UnitCode(&'a str),
    /// The Entity's `scope`, and in a temporal evolution the value of the one instance of its Scope history, which
    /// holds the Scopes the creation set.
    Scope,
    /// The `entityIdSealed` of the `ngsildproof` of the Property `attribute`.
    Seal(&'a str),
    /// The `value` of the `GeoProperty` `attribute`, written as the clause 4.7.2 string.
    GeoValue(&'a str),
    /// The `value` of the Property `attribute`.
    Value(&'a str),
    /// The `valueList` of the `ListProperty` `attribute`.
    ValueList(&'a str),
}

impl CoreString<'_> {
    /// The `JSONPath` at which an answer to `reading` holds the String, `None` for a read that answers no such member:
    /// `keyValues` and `temporalValues` keep no `unitCode` and no sub-attribute (clauses 4.5.4 and 4.5.9). The
    /// geometry the clause 4.7.2 string encodes is read in every representation, the temporal evolution included.
    /// Every Attribute of the probe carries `observedAt`, so the concise form keeps its `value` (clause 4.5.2.3), and a
    /// Core write records the Scopes it sets as one instance observed when it set them (clauses 4.3.1 and 4.5.6).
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
            (CoreString::Scope, Form::EvolutionNormalized) => Some(format!("{root}.scope[0].value")),
            (CoreString::Scope, Form::EvolutionValues) => Some(format!("{root}.scope.values[0][0]")),
            (CoreString::Seal(attribute), Form::Normalized | Form::Concise) => Some(format!("{root}.{attribute}.ngsildproof.entityIdSealed")),
            (CoreString::Seal(attribute), Form::EvolutionNormalized) => Some(format!("{root}.{attribute}[0].ngsildproof.entityIdSealed")),
            (CoreString::GeoValue(attribute) | CoreString::Value(attribute), Form::Normalized | Form::Concise) => Some(format!("{root}.{attribute}.value")),
            (CoreString::GeoValue(attribute) | CoreString::Value(attribute) | CoreString::ValueList(attribute), Form::KeyValues) => {
                Some(format!("{root}.{attribute}"))
            }
            (CoreString::GeoValue(attribute) | CoreString::Value(attribute), Form::EvolutionNormalized) => Some(format!("{root}.{attribute}[0].value")),
            (CoreString::GeoValue(attribute) | CoreString::Value(attribute), Form::EvolutionValues) => Some(format!("{root}.{attribute}.values[0][0]")),
            (CoreString::ValueList(attribute), Form::Normalized | Form::Concise) => Some(format!("{root}.{attribute}.valueList")),
            (CoreString::ValueList(attribute), Form::EvolutionNormalized) => Some(format!("{root}.{attribute}[0].valueList")),
            (CoreString::ValueList(attribute), Form::EvolutionValues) => Some(format!("{root}.{attribute}.valueLists[0][0]")),
            (CoreString::UnitCode(_) | CoreString::Seal(_), Form::KeyValues | Form::EvolutionValues) => None,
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
    /// The Property holding [`NOTE`].
    pub note: String,
    /// The `ListProperty` holding [`TAGS`].
    pub tags: String,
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
            note: namespace.suffixed("note"),
            tags: namespace.suffixed("tags"),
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
        )
        .set_member(
            &names.note,
            &written(sonic_rs::json!({"type": "Property", "value": NOTE, "observedAt": OBSERVED_AT}))?,
        )
        .set_member(
            &names.tags,
            &written(sonic_rs::json!({"type": "ListProperty", "valueList": TAGS, "observedAt": OBSERVED_AT}))?,
        );
    let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "Create Entity");
    Ok(names)
}

/// Creates `probe` on `broker`, through Create Entity, holding one Property observed at the instant every temporal
/// read's window holds, carrying an `ngsildproof` that seals the probe itself (clause 4.5.2.2, annex C.11) with its
/// `entityIdSealed` written as `spelling` states, and returns the Property's name. The Property is set on the document
/// as written, because the typed model types a seal as an identifier.
///
/// # Errors
///
/// Fails when a member cannot be built or the request cannot be sent.
pub async fn create_sealed(broker: &BrokerClient, namespace: &Namespace, probe: &Probe, spelling: Spelling) -> Result<String> {
    let sealed = namespace.suffixed("sealed");
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let property = sonic_rs::json!({
        "type": "Property",
        "value": 1,
        "observedAt": OBSERVED_AT,
        "ngsildproof": {
            "type": "Property",
            "value": proof_json(),
            "entityIdSealed": spelling.string(probe.id.as_str()),
            "entityTypeSealed": probe.entity_type.as_str()
        }
    });
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(&sealed, &property.to_string().parse::<RawJson>()?);
    let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "Create Entity");
    Ok(sealed)
}

/// The two Entities a test reads its Core Strings from: the probe, and the probe holding the seal.
#[derive(Debug, Clone)]
pub struct CoreStringProbes {
    /// The probe holding every String but the seal.
    pub probe: Probe,
    /// The names of the probe's Attributes.
    pub names: CoreStringNames,
    /// The probe holding the seal.
    pub sealed: Probe,
    /// The Property of [`CoreStringProbes::sealed`] carrying the `ngsildproof`.
    pub seal: String,
}

impl CoreStringProbes {
    /// Creates the probes numbered `first` and the one after it on `broker`, each String written as `spelling` states.
    ///
    /// # Errors
    ///
    /// Fails when a probe cannot be named or created.
    pub async fn create(broker: &BrokerClient, namespace: &Namespace, first: usize, spelling: Spelling) -> Result<CoreStringProbes> {
        let probe = Probe::numbered(namespace, first)?;
        let names = create_core_strings(broker, namespace, &probe, spelling).await?;
        let sealed = Probe::numbered(namespace, first + 1)?;
        let seal = create_sealed(broker, namespace, &sealed, spelling).await?;
        Ok(CoreStringProbes { probe, names, sealed, seal })
    }

    /// Reads both probes through `client` with every read of [`Reading::ALL`] and [`Reading::POSTED`], and records a
    /// failure for each answer that does not hold every String bare, the geometry string as its geometry object, and
    /// the Property value and the `valueList` holding untagged strings as `values` writes a string; `label` names the
    /// context in the message.
    ///
    /// # Errors
    ///
    /// Fails when a read does not answer 200.
    pub async fn expect_answered(&self, client: &BrokerClient, values: Spelling, label: &str) -> Result<()> {
        let (probe, names) = (&self.probe, &self.names);
        for (string, code) in names.unit_codes() {
            expect_core_string(client, probe, string, &sonic_rs::json!(code), label).await?;
        }
        expect_core_string(client, probe, CoreString::Scope, &sonic_rs::json!(SCOPES), label).await?;
        expect_core_string(
            client,
            &self.sealed,
            CoreString::Seal(&self.seal),
            &sonic_rs::json!(self.sealed.id.as_str()),
            label,
        )
        .await?;
        expect_core_string(client, probe, CoreString::GeoValue(&names.footprint), &point_object(), label).await?;
        expect_core_string(client, probe, CoreString::Value(&names.note), &values.string(NOTE), label).await?;
        let tags = sonic_rs::Value::from(TAGS.iter().map(|tag| values.string(tag)).collect::<Vec<_>>());
        expect_core_string(client, probe, CoreString::ValueList(&names.tags), &tags, label).await
    }
}

/// Reads `probe` through `client` with every read of [`Reading::ALL`] and [`Reading::POSTED`] that answers `string`,
/// and records a failure for each answer that does not hold `expected` there; `label` names the context in the
/// message.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_core_string(client: &BrokerClient, probe: &Probe, string: CoreString<'_>, expected: &sonic_rs::Value, label: &str) -> Result<()> {
    expect_core_string_in(client, probe, string, expected, label, Reading::ALL.into_iter().chain(Reading::POSTED)).await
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
            matches!(json_equals(&path, expected.clone()).matches(&&body), MatcherResult::Match),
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
        expect_that!(CoreString::Seal("a").path(normalized), some(eq("$[0].a.ngsildproof.entityIdSealed")));
        expect_that!(CoreString::Seal("a").path(key_values), none());
    }

    #[gtest]
    fn a_scope_is_read_from_the_scope_history_of_a_temporal_evolution() {
        let evolution = Reading {
            call: Call::Retrieve,
            form: Form::EvolutionNormalized,
        };
        let values = Reading {
            call: Call::Query,
            form: Form::EvolutionValues,
        };
        expect_that!(CoreString::Scope.path(evolution), some(eq("$.scope[0].value")));
        expect_that!(CoreString::Scope.path(values), some(eq("$[0].scope.values[0][0]")));
        expect_that!(CoreString::ValueList("a").path(values), some(eq("$[0].a.valueLists[0][0]")));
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
