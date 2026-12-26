//! The reads that answer one Entity in the `GeoJSON` representation (clauses 4.5.16, 4.5.17 and 6.3.15), and where
//! each answers the value of the `GeoProperty` it names as `geometryProperty`.
//!
//! Retrieve Entity answers a Feature, and Query Entities, by GET and by POST, a `FeatureCollection` whose one Feature
//! is the Entity, since the query selects it alone. The Feature's `geometry` is the value of the named `GeoProperty`,
//! and its `properties` hold the Entity's Attributes in the normalized, concise or simplified representation the
//! request asks for. Each answer is read as received, because the subject is the exact JSON of the value.

use crate::{body_json::json_equals, broker::BrokerClient, json_literal_probes::Probe, json_literal_reads::Call};
use bytes::Bytes;
use googletest::{
    matcher::{Matcher, MatcherResult},
    prelude::*,
};
use ngsi_ld::{
    http::{
        UncheckedRequest,
        headers::Accept,
        operation::{GeoJson, QueryEntities, QueryMethod, RepresentationSpelling, RetrieveEntity, Simplified},
    },
    model::{AttributeName, Lossless, NgsiLdMediaType},
    query::builders::SelectorTypeBuilder,
};

/// The representation of the Entity within its Feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureForm {
    /// The normalized Entity.
    Normalized,
    /// The concise Entity.
    Concise,
    /// The simplified Entity, `keyValues`.
    Simplified,
}

/// One read of the `GeoJSON` representation: an operation and the representation within the Feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureReading {
    /// The operation; a temporal evolution has no `GeoJSON` representation.
    pub call: Call,
    /// The representation within the Feature.
    pub form: FeatureForm,
}

impl FeatureReading {
    /// Every read: Retrieve Entity, and Query Entities by GET and by POST, each in every representation within the
    /// Feature.
    pub const ALL: [FeatureReading; 9] = [
        FeatureReading::of(Call::Retrieve, FeatureForm::Normalized),
        FeatureReading::of(Call::Retrieve, FeatureForm::Concise),
        FeatureReading::of(Call::Retrieve, FeatureForm::Simplified),
        FeatureReading::of(Call::Query, FeatureForm::Normalized),
        FeatureReading::of(Call::Query, FeatureForm::Concise),
        FeatureReading::of(Call::Query, FeatureForm::Simplified),
        FeatureReading::of(Call::QueryPosted, FeatureForm::Normalized),
        FeatureReading::of(Call::QueryPosted, FeatureForm::Concise),
        FeatureReading::of(Call::QueryPosted, FeatureForm::Simplified),
    ];

    /// The read of `form` through `call`.
    const fn of(call: Call, form: FeatureForm) -> FeatureReading {
        FeatureReading { call, form }
    }

    /// The `JSONPath`s at which an answer to this read holds the value of the `GeoProperty` `attribute` it names as
    /// `geometryProperty`: the Feature's `geometry`, then the Attribute among its `properties`. The Attribute carries
    /// `observedAt`, so the concise representation keeps its `value` (clause 4.5.2.3); the simplified one reduces it
    /// to its value (clause 4.5.4).
    #[must_use]
    pub fn paths(self, attribute: &str) -> [String; 2] {
        let root = match self.call {
            Call::Retrieve => "$",
            Call::Query | Call::QueryPosted => "$.features[0]",
        };
        let property = match self.form {
            FeatureForm::Normalized | FeatureForm::Concise => format!("{root}.properties.{attribute}.value"),
            FeatureForm::Simplified => format!("{root}.properties.{attribute}"),
        };
        [format!("{root}.geometry"), property]
    }
}

/// Reads `probe` through `client` as `reading` states, naming `attribute` as `geometryProperty`, and returns the body
/// as received.
///
/// # Errors
///
/// Fails when `attribute` is no Attribute name or the request cannot be built or sent.
pub async fn read_feature(client: &BrokerClient, probe: &Probe, reading: FeatureReading, attribute: &AttributeName) -> Result<Bytes> {
    let geo_json = client.with_accept(Accept::new(NgsiLdMediaType::GeoJson));
    let request = match reading.call {
        Call::Retrieve => retrieve_request(&geo_json, probe, reading.form, attribute)?,
        Call::Query => query_request(&geo_json, probe, reading.form, attribute, QueryMethod::Get)?,
        Call::QueryPosted => query_request(&geo_json, probe, reading.form, attribute, QueryMethod::Post)?,
    };
    Ok(geo_json.send_unchecked(request).await?.into_body())
}

/// The request that retrieves the probe as a Feature whose Entity is in the representation `form`.
fn retrieve_request(client: &BrokerClient, probe: &Probe, form: FeatureForm, attribute: &AttributeName) -> Result<UncheckedRequest> {
    let in_options = RepresentationSpelling::default().in_options();
    let geometry_property = Some(attribute);
    let id = &probe.id;
    Ok(match form {
        FeatureForm::Normalized => client.unchecked(
            &RetrieveEntity::builder()
                .id(id)
                .format(GeoJson {
                    form: Lossless::Normalized,
                    geometry_property,
                })
                .build(),
        )?,
        FeatureForm::Concise => client.unchecked(
            &RetrieveEntity::builder()
                .id(id)
                .format(GeoJson {
                    form: Lossless::Concise,
                    geometry_property,
                })
                .spelling(in_options)
                .build(),
        )?,
        FeatureForm::Simplified => client.unchecked(
            &RetrieveEntity::builder()
                .id(id)
                .format(GeoJson {
                    form: Simplified,
                    geometry_property,
                })
                .spelling(in_options.key_values())
                .build(),
        )?,
    })
}

/// The request that queries the probe by its type, through the binding `method`, as a `FeatureCollection` whose
/// Entities are in the representation `form`.
fn query_request(client: &BrokerClient, probe: &Probe, form: FeatureForm, attribute: &AttributeName, method: QueryMethod) -> Result<UncheckedRequest> {
    let selector = SelectorTypeBuilder::from(&probe.entity_type).build()?;
    let in_options = RepresentationSpelling::default().in_options();
    let geometry_property = Some(attribute);
    Ok(match form {
        FeatureForm::Normalized => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(GeoJson {
                    form: Lossless::Normalized,
                    geometry_property,
                })
                .method(method)
                .build(),
        )?,
        FeatureForm::Concise => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(GeoJson {
                    form: Lossless::Concise,
                    geometry_property,
                })
                .spelling(in_options)
                .method(method)
                .build(),
        )?,
        FeatureForm::Simplified => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(GeoJson {
                    form: Simplified,
                    geometry_property,
                })
                .spelling(in_options.key_values())
                .method(method)
                .build(),
        )?,
    })
}

/// Reads `probe` through `client` with every read of [`FeatureReading::ALL`], naming the `GeoProperty` `attribute` as
/// `geometryProperty`, and records a failure for each place of an answer that does not hold `expected`; `label` names
/// the case in the message.
///
/// # Errors
///
/// Fails when `attribute` is no Attribute name or a request cannot be built or sent.
pub async fn expect_value_in_features(client: &BrokerClient, probe: &Probe, attribute: &str, expected: &sonic_rs::Value, label: &str) -> Result<()> {
    let name = attribute.parse::<AttributeName>()?;
    for reading in FeatureReading::ALL {
        let body = read_feature(client, probe, reading, &name).await?;
        for path in reading.paths(attribute) {
            expect_that!(
                matches!(json_equals(&path, expected.clone()).matches(&&body), MatcherResult::Match),
                eq(true),
                "{label}, {reading:?}: {expected} is not at {path} in {}",
                String::from_utf8_lossy(&body)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        feature_reads::{FeatureForm, FeatureReading},
        json_literal_reads::Call,
    };
    use googletest::prelude::*;

    #[gtest]
    fn a_feature_holds_the_value_as_its_geometry_and_among_its_properties() {
        let retrieve = FeatureReading::of(Call::Retrieve, FeatureForm::Concise);
        expect_that!(retrieve.paths("a"), elements_are![eq("$.geometry"), eq("$.properties.a.value")]);
        let posted = FeatureReading::of(Call::QueryPosted, FeatureForm::Simplified);
        expect_that!(posted.paths("a"), elements_are![eq("$.features[0].geometry"), eq("$.features[0].properties.a")]);
    }

    #[gtest]
    fn every_read_names_one_operation_and_one_form() {
        for (index, reading) in FeatureReading::ALL.iter().enumerate() {
            expect_that!(FeatureReading::ALL[index + 1..].to_vec(), not(contains(eq(reading))));
        }
    }
}
