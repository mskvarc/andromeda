//! The ten reads that answer one Entity's JSON literal, and where each answers it.
//!
//! The reads are Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the
//! normalized, concise and `keyValues` representations of an Entity (clause 4.5.2, 4.5.3 and 4.5.4) and the normalized
//! and `temporalValues` representations of a temporal evolution (clauses 4.5.7 and 4.5.9), which has no concise one
//! (Table 6.3.12-1). Each query is sent by GET; [`Reading::POSTED`] sends the same queries through their POST binding.
//! Each answer is read as received, because the typed model reads a literal into its own form and the literal's exact
//! JSON is the subject.

use crate::{body_json::json_equals, broker::BrokerClient, json_literal_probes::Probe};
use bytes::Bytes;
use googletest::{
    matcher::{Matcher, MatcherResult},
    prelude::*,
};
use ngsi_ld::{
    http::{
        UncheckedRequest,
        operation::{
            NormalizedTemporal,
            QueryEntities,
            QueryMethod,
            QueryTemporalEvolution,
            RepresentationSpelling,
            RetrieveEntity,
            RetrieveTemporalEvolution,
            Simplified,
            SimplifiedTemporal,
            TemporalSelection,
        },
    },
    model::Lossless,
    query::{builders::SelectorTypeBuilder, temporal_query::TemporalQuery},
};

/// The instant before every instance a probe holds, which every temporal read's window opens after.
pub(crate) const WINDOW_START: &str = "2000-01-01T00:00:00Z";

/// Which operation a read is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    /// Retrieve of the one Entity by its identifier.
    Retrieve,
    /// Query by the Entity's type, which only it has.
    Query,
    /// The same query through `POST /entityOperations/query` (clause 6.23.3.1), or `POST
    /// /temporal/entityOperations/query` for a temporal evolution (clause 6.24.3.1).
    QueryPosted,
}

/// Which representation a read asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The normalized Entity.
    Normalized,
    /// The concise Entity.
    Concise,
    /// The simplified Entity, `keyValues`.
    KeyValues,
    /// The normalized temporal evolution.
    EvolutionNormalized,
    /// The simplified temporal evolution, `temporalValues`.
    EvolutionValues,
}

/// One read: an operation and a representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// The operation.
    pub call: Call,
    /// The representation.
    pub form: Form,
}

/// Where the literal is held.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    /// The `json` of the `JsonProperty` `attribute`.
    Json(&'a str),
    /// The member `member` of the structured value of the Property `attribute`.
    Member {
        /// The Property.
        attribute: &'a str,
        /// The member of its value.
        member: &'a str,
    },
    /// The value of the Property `attribute`, written as a `@json` value object.
    HasValue(&'a str),
}

impl Reading {
    /// Every read.
    pub const ALL: [Reading; 10] = [
        Reading::of(Call::Retrieve, Form::Normalized),
        Reading::of(Call::Retrieve, Form::Concise),
        Reading::of(Call::Retrieve, Form::KeyValues),
        Reading::of(Call::Retrieve, Form::EvolutionNormalized),
        Reading::of(Call::Retrieve, Form::EvolutionValues),
        Reading::of(Call::Query, Form::Normalized),
        Reading::of(Call::Query, Form::Concise),
        Reading::of(Call::Query, Form::KeyValues),
        Reading::of(Call::Query, Form::EvolutionNormalized),
        Reading::of(Call::Query, Form::EvolutionValues),
    ];

    /// Every query of [`Reading::ALL`] sent through its POST binding.
    pub const POSTED: [Reading; 5] = [
        Reading::of(Call::QueryPosted, Form::Normalized),
        Reading::of(Call::QueryPosted, Form::Concise),
        Reading::of(Call::QueryPosted, Form::KeyValues),
        Reading::of(Call::QueryPosted, Form::EvolutionNormalized),
        Reading::of(Call::QueryPosted, Form::EvolutionValues),
    ];

    /// The read of `form` through `call`.
    const fn of(call: Call, form: Form) -> Reading {
        Reading { call, form }
    }

    /// The `JSONPath` at which an answer to this read holds the literal of `subject`. A query answers an array of one,
    /// so its path starts below the first item. The Property of a probe carries `observedAt`, so the concise form
    /// keeps its `value` (clause 4.5.2.3), and the broker writes `value` for a Property whatever alias the @context
    /// gives `hasValue`; only `keyValues` reduces a Property to its value (clause 4.5.4).
    #[must_use]
    pub fn path(self, subject: Subject<'_>) -> String {
        let root = match self.call {
            Call::Retrieve => "$",
            Call::Query | Call::QueryPosted => "$[0]",
        };
        match subject {
            Subject::Json(attribute) => match self.form {
                Form::Normalized | Form::Concise | Form::KeyValues => format!("{root}.{attribute}.json"),
                Form::EvolutionNormalized => format!("{root}.{attribute}[0].json"),
                Form::EvolutionValues => format!("{root}.{attribute}.jsons[0][0].json"),
            },
            Subject::Member { attribute, member } => match self.form {
                Form::Normalized | Form::Concise => format!("{root}.{attribute}.value.{member}"),
                Form::KeyValues => format!("{root}.{attribute}.{member}"),
                Form::EvolutionNormalized => format!("{root}.{attribute}[0].value.{member}"),
                Form::EvolutionValues => format!("{root}.{attribute}.values[0][0].{member}"),
            },
            Subject::HasValue(attribute) => match self.form {
                Form::Normalized | Form::Concise => format!("{root}.{attribute}.value"),
                Form::KeyValues => format!("{root}.{attribute}"),
                Form::EvolutionNormalized => format!("{root}.{attribute}[0].value"),
                Form::EvolutionValues => format!("{root}.{attribute}.values[0][0]"),
            },
        }
    }
}

/// Reads `probe` through `client` as `reading` states, answered 200, and returns the body as received.
///
/// # Errors
///
/// Fails when the broker does not answer 200.
pub async fn read(client: &BrokerClient, probe: &Probe, reading: Reading) -> Result<Bytes> {
    let request = match reading.call {
        Call::Retrieve => retrieve_request(client, probe, reading.form)?,
        Call::Query => query_request(client, probe, reading.form, QueryMethod::Get)?,
        Call::QueryPosted => query_request(client, probe, reading.form, QueryMethod::Post)?,
    };
    Ok(client.send_unchecked(request).await?.into_body())
}

/// The request that retrieves the probe in the representation `form`.
fn retrieve_request(client: &BrokerClient, probe: &Probe, form: Form) -> Result<UncheckedRequest> {
    let in_options = RepresentationSpelling::default().in_options();
    let window = TemporalQuery::after(WINDOW_START.parse()?);
    let id = &probe.id;
    Ok(match form {
        Form::Normalized => client.unchecked(&RetrieveEntity::builder().id(id).format(Lossless::Normalized).build())?,
        Form::Concise => client.unchecked(&RetrieveEntity::builder().id(id).format(Lossless::Concise).spelling(in_options).build())?,
        Form::KeyValues => client.unchecked(&RetrieveEntity::builder().id(id).format(Simplified).spelling(in_options.key_values()).build())?,
        Form::EvolutionNormalized => client.unchecked(
            &RetrieveTemporalEvolution::builder()
                .id(id)
                .selection(TemporalSelection::Query(&window))
                .format(NormalizedTemporal)
                .build(),
        )?,
        Form::EvolutionValues => client.unchecked(
            &RetrieveTemporalEvolution::builder()
                .id(id)
                .selection(TemporalSelection::Query(&window))
                .format(SimplifiedTemporal)
                .build(),
        )?,
    })
}

/// The request that queries the probe by its type in the representation `form`, through the binding `method`.
fn query_request(client: &BrokerClient, probe: &Probe, form: Form, method: QueryMethod) -> Result<UncheckedRequest> {
    let selector = SelectorTypeBuilder::from(&probe.entity_type).build()?;
    let in_options = RepresentationSpelling::default().in_options();
    let window = TemporalQuery::after(WINDOW_START.parse()?);
    Ok(match form {
        Form::Normalized => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(Lossless::Normalized)
                .method(method)
                .build(),
        )?,
        Form::Concise => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(Lossless::Concise)
                .spelling(in_options)
                .method(method)
                .build(),
        )?,
        Form::KeyValues => client.unchecked(
            &QueryEntities::builder()
                .entity_type(&selector)
                .format(Simplified)
                .spelling(in_options.key_values())
                .method(method)
                .build(),
        )?,
        Form::EvolutionNormalized => client.unchecked(
            &QueryTemporalEvolution::builder()
                .entity_type(&selector)
                .temporal_q(&window)
                .format(NormalizedTemporal)
                .method(method)
                .build(),
        )?,
        Form::EvolutionValues => client.unchecked(
            &QueryTemporalEvolution::builder()
                .entity_type(&selector)
                .temporal_q(&window)
                .format(SimplifiedTemporal)
                .method(method)
                .build(),
        )?,
    })
}

/// Records a failure unless `body` holds `expected` at the path `reading` gives for `subject`; `label` names the
/// context in the message.
pub fn expect_as_written(body: &Bytes, reading: Reading, subject: Subject<'_>, expected: &sonic_rs::Value, label: &str) {
    let path = reading.path(subject);
    expect_that!(
        matches!(json_equals(&path, expected.clone()).matches(&body), MatcherResult::Match),
        eq(true),
        "{label}, {reading:?}: {expected} is not at {path} in {}",
        String::from_utf8_lossy(body)
    );
}

/// Reads `probe` through `client` with every [`Reading::ALL`] and records a failure for each answer that does not
/// hold `expected` as written at the place of `subject`.
///
/// # Errors
///
/// Fails when a read does not answer 200.
pub async fn expect_everywhere(client: &BrokerClient, probe: &Probe, subject: Subject<'_>, expected: &sonic_rs::Value, label: &str) -> Result<()> {
    for reading in Reading::ALL {
        let body = read(client, probe, reading).await?;
        expect_as_written(&body, reading, subject, expected, label);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::json_literal_reads::{Call, Form, Reading, Subject};
    use googletest::prelude::*;

    #[gtest]
    fn a_query_answers_below_the_first_item() {
        let query = Reading::of(Call::Query, Form::Normalized);
        expect_that!(query.path(Subject::Json("a")), eq("$[0].a.json"));
        let retrieve = Reading::of(Call::Retrieve, Form::EvolutionValues);
        expect_that!(retrieve.path(Subject::Json("a")), eq("$.a.jsons[0][0].json"));
        let posted = Reading::of(Call::QueryPosted, Form::KeyValues);
        expect_that!(posted.path(Subject::HasValue("a")), eq("$[0].a"));
    }

    #[gtest]
    fn every_posted_read_is_a_query_of_every_read() {
        for posted in Reading::POSTED {
            expect_that!(posted.call, eq(Call::QueryPosted));
            expect_that!(Reading::ALL, contains(eq(Reading::of(Call::Query, posted.form))));
        }
    }

    #[gtest]
    fn every_read_names_a_place_for_every_subject() {
        for reading in Reading::ALL {
            expect_that!(reading.path(Subject::Json("a")), starts_with("$"));
            expect_that!(reading.path(Subject::Member { attribute: "a", member: "m" }), contains_substring("m"));
            expect_that!(reading.path(Subject::HasValue("a")), contains_substring("a"));
        }
    }
}
