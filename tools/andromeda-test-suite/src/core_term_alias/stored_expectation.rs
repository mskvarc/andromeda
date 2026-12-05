//! What a row's writers check: each Create Entity answers as the row expects, and Retrieve Entity answers the member
//! as JSON-LD 1.1 expansion reads it.

use crate::{
    body_json::json_equals,
    broker::BrokerClient,
    core_term_alias::{Delivery, Place, Probes, Reads, Writers, Written, property, under_core},
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    problem::{answered, problem},
    unchecked_page::Answer,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, RawJson},
};

/// Creates the probe through `writer` with `written` as the one member it adds to the Entity, and returns the answer.
async fn create(writer: &BrokerClient, probe: &Probe, written: Written<'_>) -> Result<Answer> {
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let (name, text) = match written {
        Written::Attribute(node) => (probe.attribute.as_str(), node),
        Written::Member { name, text } => (name, text),
    };
    let member = text.parse::<RawJson>()?;
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(name, &member);
    let request = writer.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    Ok(writer.send_unchecked(request).await)
}

impl Writers {
    /// The clients with how each names the document.
    #[must_use]
    pub const fn each(&self) -> [(Delivery, &BrokerClient); 2] {
        [(Delivery::Body, &self.body), (Delivery::Link, &self.link)]
    }

    /// Creates a probe through each client with the Property `{"type": "Property", "t": <written>}` and records a
    /// failure unless the answer is 201 and Retrieve Entity answers `expected` as the `value`, under the Core @context
    /// and, as `reads` states, under the stored @context that defines the term.
    ///
    /// # Errors
    ///
    /// Fails when a probe cannot be named or sent, or a Retrieve Entity does not answer 200 after a 201.
    pub async fn expect_value_stored(
        &self,
        core: &BrokerClient,
        reads: Reads,
        probes: &mut Probes<'_>,
        written: &str,
        expected: &serde_json::Value,
    ) -> Result<()> {
        let node = property(written);
        self.expect_stored(core, reads, probes, Written::Attribute(&node), Place::Attribute("value"), expected)
            .await
    }

    /// Creates a probe through each client with `written` and records a failure unless the answer is 201 and Retrieve
    /// Entity answers `expected` at `place`, under the Core @context and, as `reads` states, under the stored @context
    /// that defines the term.
    ///
    /// # Errors
    ///
    /// Fails when a probe cannot be named or sent, or a Retrieve Entity does not answer 200 after a 201.
    pub async fn expect_stored(
        &self,
        core: &BrokerClient,
        reads: Reads,
        probes: &mut Probes<'_>,
        written: Written<'_>,
        place: Place<'_>,
        expected: &serde_json::Value,
    ) -> Result<()> {
        let under_aliasing = (reads == Reads::CoreAndAliasing).then_some(expected);
        self.expect_read(core, probes, written, place, expected, under_aliasing).await
    }

    /// Creates a probe through each client with the Property `{"type": "Property", "t": <written>}` and records a
    /// failure unless the answer is 201 and Retrieve Entity answers `core_answer` as the `value` under the Core @context
    /// and `aliasing_answer` under the stored @context that defines the term, whose defaults the Core term takes there.
    ///
    /// # Errors
    ///
    /// Fails when a probe cannot be named or sent, or a Retrieve Entity does not answer 200 after a 201.
    pub async fn expect_value_read_as(
        &self,
        core: &BrokerClient,
        probes: &mut Probes<'_>,
        written: &str,
        core_answer: &serde_json::Value,
        aliasing_answer: &serde_json::Value,
    ) -> Result<()> {
        let node = property(written);
        self.expect_read(
            core,
            probes,
            Written::Attribute(&node),
            Place::Attribute("value"),
            core_answer,
            Some(aliasing_answer),
        )
        .await
    }

    /// Creates a probe through each client with `written` and records a failure unless the answer is 201 and Retrieve
    /// Entity answers `core_answer` at `place` under the Core @context and, when given, `aliasing_answer` under the
    /// stored @context that defines the term.
    async fn expect_read(
        &self,
        core: &BrokerClient,
        probes: &mut Probes<'_>,
        written: Written<'_>,
        place: Place<'_>,
        core_answer: &serde_json::Value,
        aliasing_answer: Option<&serde_json::Value>,
    ) -> Result<()> {
        let retrieve = Reading {
            call: Call::Retrieve,
            form: Form::Normalized,
        };
        let aliasing = under_core(&self.link);
        for (delivery, writer) in self.each() {
            let probe = probes.draw()?;
            let label = format!("{} as {delivery:?}: {written:?}", self.document);
            let answer = create(writer, &probe, written).await?;
            expect_that!(&answer, answered(StatusCode::CREATED), "{label}");
            if answer.as_ref().is_ok_and(|response| response.status() == StatusCode::CREATED) {
                let path = place.path(&probe);
                let read_under_core = read(core, &probe, retrieve).await?;
                // clone: the matcher owns the value it compares with
                expect_that!(&read_under_core, json_equals(&path, core_answer.clone()), "core, {label}");
                if let Some(expected) = aliasing_answer {
                    let read_under_aliasing = read(&aliasing, &probe, retrieve).await?;
                    // clone: the matcher owns the value it compares with
                    expect_that!(&read_under_aliasing, json_equals(&path, expected.clone()), "aliasing, {label}");
                }
            }
        }
        Ok(())
    }

    /// Creates a probe through each client with `written` and records a failure unless the answer is 400
    /// `BadRequestData`.
    ///
    /// # Errors
    ///
    /// Fails when a probe cannot be named or sent.
    pub async fn expect_refused(&self, probes: &mut Probes<'_>, written: Written<'_>) -> Result<()> {
        for (delivery, writer) in self.each() {
            let probe = probes.draw()?;
            let answer = create(writer, &probe, written).await?;
            expect_that!(
                &answer,
                problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
                "{} as {delivery:?}: {written:?}",
                self.document
            );
        }
        Ok(())
    }
}
