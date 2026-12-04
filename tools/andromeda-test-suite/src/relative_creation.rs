//! The Create Entity requests that write a relative reference where the specification asks for a URI (clauses 5.2.4,
//! 5.2.6 and 5.2.37), and the refusal each is answered with.
//!
//! The model holds a URI wherever the specification does, so each reference is written as text over an entity the
//! model builds.

use crate::{
    base_identifiers::{BaseIdentifiers, BaseIdentifiersError},
    broker::BrokerClient,
    problem::problem,
};
use googletest::{Result as TestResult, expect_that};
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, UncheckedRequest, operation::CreateEntity},
    model::{Entity, ErrorType, Input, Lossless, RawJson},
};
use serde_json::{Value, json};

/// The detail of the refusal of an Entity whose `id` is a relative reference.
pub const ENTITY_ID_DETAIL: &str =
    "the request body does not decode: the value at /id is refused: invalid 'id' member: invalid URI: not a valid URN, URL or IRI";

/// The detail of the refusal of a Relationship `owner` whose `object` is a relative reference.
pub const OBJECT_DETAIL: &str =
    "the request body does not decode: the value at /owner/object is refused: invalid 'object' member: invalid URI: not a valid URN, URL or IRI";

/// The detail of the refusal of an attribute instance of `owner` whose `datasetId` is a relative reference.
pub const DATASET_ID_DETAIL: &str = "the request body does not decode: the value at /owner/datasetId is refused: invalid 'datasetId' member: invalid datasetId value: invalid URI: not a valid URN, URL or IRI";

/// The detail of the refusal of a `ListRelationship` `route` whose `objectList` entry is a relative reference, written
/// as an object or as a string alike.
pub const OBJECT_LIST_DETAIL: &str =
    "the request body does not decode: the value at /route/objectList is refused: invalid 'objectList' member: invalid URI: not a valid URN, URL or IRI";

/// A Create Entity request that writes one relative reference, with the `detail` of its refusal.
#[derive(Debug)]
pub struct RelativeCreation {
    /// What the request writes relative, in words.
    pub label: &'static str,
    /// The `detail` of the refusal.
    pub detail: &'static str,
    /// The valid entity the request is built from.
    entity: Entity<Input>,
    /// The body, which holds the relative reference.
    document: UncheckedDocument,
}

impl RelativeCreation {
    /// The request, written through `client`, which sets the `@context`.
    ///
    /// # Errors
    ///
    /// Returns the failure of the client when it refuses to write the request.
    pub fn request(&self, client: &BrokerClient) -> TestResult<UncheckedRequest> {
        Ok(client
            .unchecked(&CreateEntity::builder().entity(&self.entity).build())?
            .document(&self.document))
    }

    /// Requires Create Entity through `client` to answer 400 `BadRequestData` with the detail of the refusal.
    ///
    /// # Errors
    ///
    /// Returns the failure of the client when it refuses to write the request.
    pub async fn expect_refused(&self, client: &BrokerClient, label: &str) -> TestResult<()> {
        let request = self.request(client)?;
        expect_that!(
            &client.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(self.detail),
            "{label}: {}",
            self.label
        );
        Ok(())
    }
}

impl BaseIdentifiers {
    /// The Create Entity requests that write a relative reference: an `id`, a Relationship's `object`, an attribute
    /// instance's `datasetId`, an `objectList` entry written as an object and a concise `objectList` entry, in this
    /// order.
    ///
    /// # Errors
    ///
    /// Returns [`BaseIdentifiersError`] when the entity or a member is not valid.
    pub fn relative_creations(&self) -> Result<Vec<RelativeCreation>, BaseIdentifiersError> {
        let plain = Entity::builder()
            .id(self.e1.clone())
            .entity_type(self.entity_type.clone())
            .property("speed", 3)
            .build()?;
        let id = RelativeCreation {
            label: "an id",
            detail: ENTITY_ID_DETAIL,
            document: UncheckedDocument::from_entity(&plain, Lossless::Normalized).set_text("id", "e1"),
            entity: plain,
        };
        let attribute = |label, detail, name: &str, member: &Value| -> Result<RelativeCreation, BaseIdentifiersError> {
            let entity = self.bare_entity()?;
            let member: RawJson = member.to_string().parse()?;
            Ok(RelativeCreation {
                label,
                detail,
                document: UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(name, &member),
                entity,
            })
        };
        Ok(vec![
            id,
            attribute("an object", OBJECT_DETAIL, "owner", &json!({"type": "Relationship", "object": "e2"}))?,
            attribute(
                "a datasetId",
                DATASET_ID_DETAIL,
                "owner",
                &json!({"type": "Relationship", "object": self.e2.as_str(), "datasetId": "d1"}),
            )?,
            attribute(
                "an objectList entry written as an object",
                OBJECT_LIST_DETAIL,
                "route",
                &json!({"type": "ListRelationship", "objectList": [{"object": "s1"}]}),
            )?,
            attribute("a concise objectList entry", OBJECT_LIST_DETAIL, "route", &json!({"objectList": ["s1"]}))?,
        ])
    }
}
