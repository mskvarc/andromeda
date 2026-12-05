//! The identifiers, entities and `@context` values of the tests on a user `@context` that sets `@base` (clause 5.5.7).
//!
//! Every identifier of a test lies under one base the test's namespace owns, so an answer that wrote an identifier
//! relative to that base differs from the identifier stored. The raw checks compare the text of each identifier member
//! of an answer with the text stored, where the typed model reads a URI by its equivalence class and would not tell the
//! two apart.

use crate::{
    attribute_matcher::{AttributeMatcher, attribute_of, property, relationship},
    body_json::json_equals,
    broker::BrokerClient,
    core_context::{CoreContextError, InlineContextClientError, core_entry, under_inline_context},
    entity_matcher::has_attribute,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::{Namespace, NamespaceError},
    nth::nth,
};
use bytes::Bytes;
use googletest::{
    expect_that,
    matchers::{all, eq, len},
};
use ngsi_ld::model::{
    AttributeKind,
    BuildError,
    Context,
    ContextEntry,
    DatasetId,
    Entity,
    EntityId,
    EntityTypeName,
    InlineContext,
    InlineContextError,
    Input,
    InvalidJson,
    ListRelationship,
    Output,
    Relationship,
    UriError,
    VocabTerm,
    evolution::TemporalEntity,
    geometry::{GeometryError, Position, Shape},
};
use serde_json::{Value, json};

/// Why the identifiers or the `@context` cannot be built.
#[derive(Debug, thiserror::Error)]
pub enum BaseIdentifiersError {
    /// The entity type is not a name.
    #[error("the entity type of the namespace is not a name")]
    Namespace(#[from] NamespaceError),
    /// An identifier is not a URI.
    #[error("an identifier is not a URI")]
    Uri(#[from] UriError),
    /// The shared entity is not valid.
    #[error("the shared entity cannot be built")]
    Entity(#[from] BuildError),
    /// The shared entity's geometry is not valid.
    #[error("the geometry of the shared entity is not valid")]
    Geometry(#[from] GeometryError),
    /// The core `@context` cannot be named.
    #[error(transparent)]
    Core(#[from] CoreContextError),
    /// The `@base` definition is not an inline context.
    #[error("the @base definition is not an inline context")]
    Inline(#[from] InlineContextError),
    /// A member written as text is not JSON.
    #[error("a member is not JSON")]
    Json(#[from] InvalidJson),
}

/// The text of the inline context definition `{"@base": <base>}`, which holds `null` for a `base` of `None`.
fn base_text(base: Option<&str>) -> String {
    json!({"@base": base}).to_string()
}

/// The inline context definition `{"@base": <base>}`, which holds `null` for a `base` of `None`.
///
/// # Errors
///
/// Returns [`InlineContextError`] when the definition does not read back as an object, which it always does.
pub fn base_definition(base: Option<&str>) -> Result<InlineContext, InlineContextError> {
    base_text(base).parse()
}

/// `broker` writing every body as `application/ld+json` under the `@base` definition for `base` followed by the core
/// `@context`, both carried in the body.
///
/// # Errors
///
/// Returns [`InlineContextClientError`] when the core `@context` cannot be named or the client refuses the `@context`.
pub fn under_base(broker: &BrokerClient, base: Option<&str>) -> Result<BrokerClient, InlineContextClientError> {
    under_inline_context(broker, &base_text(base))
}

/// The `@context` an `application/ld+json` body carries to set `base`: the `@base` definition, then the core `@context`.
///
/// # Errors
///
/// Returns [`BaseIdentifiersError`] when the core `@context` cannot be named.
pub fn based_context(base: Option<&str>) -> Result<Context, BaseIdentifiersError> {
    Ok(Context::Multiple(vec![ContextEntry::Inline(base_definition(base)?), core_entry()?]))
}

/// The `@context` document a context server hands out to set `base`: `{"@context": {"@base": <base>}}`, with `null` for
/// a `base` of `None`.
#[must_use]
pub fn base_document(base: Option<&str>) -> String {
    json!({"@context": {"@base": base}}).to_string()
}

/// The identifiers of one test, all under a base the test's namespace owns, and the entity that holds them.
#[derive(Debug, Clone)]
pub struct BaseIdentifiers {
    /// The base the identifiers lie under.
    base: String,
    /// The entity type the shared entity has, which only this test selects on.
    pub entity_type: EntityTypeName,
    /// The shared entity.
    pub e1: EntityId,
    /// The object of the shared entity's `owner` and `parent`.
    pub e2: EntityId,
    /// The first entry of the shared entity's `route`.
    pub s1: EntityId,
    /// The second entry of the shared entity's `route`.
    pub s2: EntityId,
    /// The dataset of the shared entity's `owner`.
    pub d1: DatasetId,
    /// The node a Property value refers to.
    pub n1: EntityId,
}

impl BaseIdentifiers {
    /// The identifiers `<base>e1` and so on, under the base `https://test.andromeda/<namespace>/things/`.
    ///
    /// # Errors
    ///
    /// Returns [`BaseIdentifiersError`] when the namespace breaks an identifier.
    pub fn under_base(namespace: &Namespace) -> Result<BaseIdentifiers, BaseIdentifiersError> {
        let base = format!("https://test.andromeda/{namespace}/things/");
        let texts = ["e1", "e2", "s1", "s2", "d1", "n1"].map(|tail| format!("{base}{tail}"));
        BaseIdentifiers::from_texts(namespace, base, texts)
    }

    /// The URNs `urn:ngsi-ld:Repro:<namespace>:1` and so on, which the base `urn:ngsi-ld:` could shorten.
    ///
    /// # Errors
    ///
    /// Returns [`BaseIdentifiersError`] when the namespace breaks an identifier.
    pub fn urns(namespace: &Namespace) -> Result<BaseIdentifiers, BaseIdentifiersError> {
        let texts = [
            format!("urn:ngsi-ld:Repro:{namespace}:1"),
            format!("urn:ngsi-ld:Repro:{namespace}:2"),
            format!("urn:ngsi-ld:Stop:{namespace}:1"),
            format!("urn:ngsi-ld:Stop:{namespace}:2"),
            format!("urn:ngsi-ld:Dataset:{namespace}:1"),
            format!("urn:ngsi-ld:Node:{namespace}:1"),
        ];
        BaseIdentifiers::from_texts(namespace, "urn:ngsi-ld:".to_owned(), texts)
    }

    /// The identifiers written as `texts`, in the order `e1`, `e2`, `s1`, `s2`, `d1`, `n1`.
    fn from_texts(namespace: &Namespace, base: String, [e1, e2, s1, s2, d1, n1]: [String; 6]) -> Result<BaseIdentifiers, BaseIdentifiersError> {
        Ok(BaseIdentifiers {
            base,
            entity_type: namespace.entity_type("Repro")?,
            e1: e1.parse()?,
            e2: e2.parse()?,
            s1: s1.parse()?,
            s2: s2.parse()?,
            d1: d1.parse()?,
            n1: n1.parse()?,
        })
    }

    /// The base the identifiers lie under, as text.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The identifier `tail` below the base.
    ///
    /// # Errors
    ///
    /// Returns [`UriError`] when `tail` breaks the identifier.
    pub fn under(&self, tail: &str) -> Result<EntityId, UriError> {
        format!("{}{tail}", self.base).parse()
    }

    /// The `@context` that sets the base of the identifiers: the `@base` definition, then the core `@context`.
    ///
    /// # Errors
    ///
    /// Returns [`BaseIdentifiersError`] when the core `@context` cannot be named.
    pub fn body_context(&self) -> Result<Context, BaseIdentifiersError> {
        based_context(Some(&self.base))
    }

    /// The entity under `e1` of type `entity_type` that holds no attribute.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when the identifier or the type is not valid.
    pub fn bare_entity(&self) -> Result<Entity<Input>, BuildError> {
        Entity::builder().id(self.e1.clone()).entity_type(self.entity_type.clone()).build()
    }

    /// The shared entity under the identifier `id`: `owner` to `e2` in the dataset `d1`, `parent` to `e2`, a `route`
    /// through `s1` and `s2`, `speed` 3 and a `location`, with `parent_object_type` as the `objectType` of `parent`.
    ///
    /// # Errors
    ///
    /// Returns [`BaseIdentifiersError`] when a member is not valid.
    pub fn entity(&self, id: &EntityId, parent_object_type: Option<VocabTerm>) -> Result<Entity<Input>, BaseIdentifiersError> {
        Ok(Entity::builder()
            .id(id.clone())
            .entity_type(self.entity_type.clone())
            .relationship("owner", Relationship::builder(self.e2.clone()).dataset_id(self.d1.clone()))
            .relationship("parent", Relationship::builder(self.e2.clone()).maybe_object_type(parent_object_type))
            .list_relationship("route", ListRelationship::builder(vec![self.s1.clone(), self.s2.clone()]))
            .property("speed", 3)
            .geo_property("location", Shape::Point(Position::try_new(17.1, 48.1)?))
            .build()?)
    }

    /// Requires `entity`, read in normalized or concise representation, to hold what [`entity`](Self::entity) writes
    /// under `e1`.
    pub fn expect_entity(&self, entity: &Entity<Output>, label: &str) {
        expect_that!(entity, has_id(&self.e1), "{label}");
        expect_that!(
            entity,
            has_attribute("owner", relationship().object(self.e2.clone()).with_dataset_id(self.d1.clone())),
            "{label}"
        );
        expect_that!(entity, has_attribute("parent", relationship().object(self.e2.clone())), "{label}");
        expect_that!(entity, has_attribute("route", self.route()), "{label}");
        expect_that!(entity, has_attribute("speed", property().value(3)), "{label}");
    }

    /// Requires `evolution` to hold one instance of `owner`, `parent` and `route` as [`entity`](Self::entity) writes
    /// them, under `e1`.
    pub fn expect_evolution(&self, evolution: &TemporalEntity<Output>, label: &str) {
        expect_that!(evolution, has_id(&self.e1), "{label}");
        expect_that!(
            evolution,
            has_evolution(
                "owner",
                all!(len(eq(1)), nth(0, relationship().object(self.e2.clone()).with_dataset_id(self.d1.clone())))
            ),
            "{label}"
        );
        expect_that!(
            evolution,
            has_evolution("parent", all!(len(eq(1)), nth(0, relationship().object(self.e2.clone())))),
            "{label}"
        );
        expect_that!(evolution, has_evolution("route", all!(len(eq(1)), nth(0, self.route()))), "{label}");
    }

    /// The requirements on `route`: a `ListRelationship` of `s1` and `s2`.
    fn route(&self) -> AttributeMatcher {
        attribute_of(AttributeKind::ListRelationship)
            .list_length(2)
            .list_object(0, self.s1.clone())
            .list_object(1, self.s2.clone())
    }

    /// Requires the entity at `root` of `body`, an answer in normalized representation, to write every identifier of
    /// [`entity`](Self::entity) as it is stored, byte for byte.
    pub fn expect_normalized(&self, body: &Bytes, root: &str, label: &str) {
        expect_members(body, root, label, [("id", json!(self.e1.as_str()))]);
        self.expect_attributes(body, root, label);
    }

    /// Requires the object at `root` of `body` to write the identifiers of the attributes of [`entity`](Self::entity),
    /// in normalized representation, as they are stored, byte for byte.
    pub fn expect_attributes(&self, body: &Bytes, root: &str, label: &str) {
        expect_members(
            body,
            root,
            label,
            [
                ("owner.object", json!(self.e2.as_str())),
                ("owner.datasetId", json!(self.d1.to_string())),
                ("parent.object", json!(self.e2.as_str())),
                ("route.objectList", self.route_entries()),
            ],
        );
    }

    /// Requires the entity at `root` of `body`, an answer in temporal representation, to write every identifier of
    /// [`entity`](Self::entity) as it is stored, byte for byte.
    pub fn expect_temporal(&self, body: &Bytes, root: &str, label: &str) {
        expect_members(
            body,
            root,
            label,
            [
                ("id", json!(self.e1.as_str())),
                ("owner[0].object", json!(self.e2.as_str())),
                ("owner[0].datasetId", json!(self.d1.to_string())),
                ("parent[0].object", json!(self.e2.as_str())),
                ("route[0].objectList", self.route_entries()),
            ],
        );
    }

    /// The `objectList` of the shared entity's `route` as normalized representation writes it.
    fn route_entries(&self) -> Value {
        json!([{"object": self.s1.as_str()}, {"object": self.s2.as_str()}])
    }
}

/// Requires each member of `members`, a path below `root` with the value it holds, to be found in `body` exactly once
/// and to equal that value.
fn expect_members<const N: usize>(body: &Bytes, root: &str, label: &str, members: [(&str, Value); N]) {
    for (path, expected) in members {
        expect_that!(body, json_equals(&format!("{root}.{path}"), expected), "{label}: {path}");
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        base_identifiers::{BaseIdentifiers, base_definition, base_document},
        namespace::Namespace,
    };
    use googletest::prelude::*;

    #[gtest]
    fn the_identifiers_lie_under_the_base_of_the_namespace() -> Result<()> {
        let namespace = Namespace::fresh();
        let ids = BaseIdentifiers::under_base(&namespace)?;
        expect_that!(ids.base(), eq(&format!("https://test.andromeda/{namespace}/things/")));
        expect_that!(ids.e1.as_str(), eq(&format!("{}e1", ids.base())));
        expect_that!(ids.d1.to_string(), eq(&format!("{}d1", ids.base())));
        verify_that!(ids.n1.as_str(), eq(&format!("{}n1", ids.base())))
    }

    #[gtest]
    fn the_urns_start_with_the_base_that_could_shorten_them() -> Result<()> {
        let namespace = Namespace::fresh();
        let ids = BaseIdentifiers::urns(&namespace)?;
        expect_that!(ids.e1.as_str(), starts_with(ids.base()));
        expect_that!(ids.d1.to_string(), starts_with(ids.base()));
        verify_that!(ids.s2.as_str(), eq(&format!("urn:ngsi-ld:Stop:{namespace}:2")))
    }

    #[gtest]
    fn a_base_definition_holds_the_base_or_null() -> Result<()> {
        expect_that!(base_definition(Some("urn:ngsi-ld:"))?.to_string(), eq(r#"{"@base":"urn:ngsi-ld:"}"#));
        verify_that!(base_definition(None)?.to_string(), eq(r#"{"@base":null}"#))
    }

    #[gtest]
    fn a_base_document_wraps_the_definition_in_a_context() {
        expect_that!(base_document(Some("things/")), eq(r#"{"@context":{"@base":"things/"}}"#));
        expect_that!(base_document(None), eq(r#"{"@context":{"@base":null}}"#));
    }

    #[gtest]
    fn the_shared_entity_is_written_under_the_identifier_given() -> Result<()> {
        let namespace = Namespace::fresh();
        let ids = BaseIdentifiers::under_base(&namespace)?;
        let entity = ids.entity(&ids.s1, None)?;
        verify_that!(entity.id, eq(&ids.s1))
    }

    #[gtest]
    fn an_identifier_below_the_base_is_the_base_followed_by_the_tail() -> Result<()> {
        let namespace = Namespace::fresh();
        let ids = BaseIdentifiers::under_base(&namespace)?;
        verify_that!(ids.under("a")?.as_str(), eq(&format!("{}a", ids.base())))
    }
}
