//! A member written under a user term for a core term (clause 5.5.7): the @context that defines the term, the two ways a
//! request names it, and the Create Entity that writes one member under it.
//!
//! Every row defines the one term [`TERM`], so a row differs from another only by the core term it maps to and the
//! members of its definition. A request names the @context in its body and, separately, through a `Link` header to a
//! stored copy of the same document, and both must give the reading JSON-LD 1.1 expansion gives the member as written.

use crate::{broker::BrokerClient, core_context::core_entry, hosted_context::HostedContext, json_literal_probes::Probe, namespace::Namespace};
use googletest::prelude::*;
use iri_rs::{Iri, iri};
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType},
};

mod stored_expectation;

/// The term every row defines.
pub const TERM: &str = "t";

/// The expanded name of `hasValue`.
const HAS_VALUE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasValue");

/// The expanded name of `hasObject`.
const HAS_OBJECT: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasObject");

/// The expanded name of `datasetId`.
const DATASET_ID: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/datasetId");

/// The expanded name of `instanceId`.
const INSTANCE_ID: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/instanceId");

/// The expanded name of `hasVocab`.
const HAS_VOCAB: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasVocab");

/// The expanded name of `hasValueType`.
const HAS_VALUE_TYPE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasValueType");

/// The expanded name of `hasObjectType`.
const HAS_OBJECT_TYPE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasObjectType");

/// The expanded name of `hasValueList`.
const HAS_VALUE_LIST: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasValueList");

/// The expanded name of `hasObjectList`.
const HAS_OBJECT_LIST: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasObjectList");

/// The expanded name of `hasLanguageMap`.
const HAS_LANGUAGE_MAP: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasLanguageMap");

/// The expanded name of `hasJSON`.
const HAS_JSON: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasJSON");

/// The expanded name of `observedAt`.
const OBSERVED_AT: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/observedAt");

/// The expanded name of `unitCode`.
const UNIT_CODE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/unitCode");

/// The expanded name of `scope`.
const SCOPE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/scope");

/// The expanded name of `expiresAt`.
const EXPIRES_AT: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/expiresAt");

/// The expanded name of `location`.
const LOCATION: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/location");

/// The expanded name of the `GeoJSON` `coordinates` member.
const COORDINATES: Iri<&str> = iri!("https://purl.org/geojson/vocab#coordinates");

/// The expanded name of the `GeoJSON` `bbox` member.
const BBOX: Iri<&str> = iri!("https://purl.org/geojson/vocab#bbox");

/// The core terms a row defines another term for, named by the member they are written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Core {
    /// `value`, the value of a Property.
    HasValue,
    /// `object`, the target of a Relationship, typed `@id` in the Core @context.
    HasObject,
    /// `datasetId`, typed `@id` in the Core @context.
    DatasetId,
    /// `instanceId`, typed `@id` in the Core @context.
    InstanceId,
    /// `vocab`, the values of a `VocabProperty`, typed `@vocab` in the Core @context.
    HasVocab,
    /// `valueType`, typed `@vocab` in the Core @context.
    HasValueType,
    /// `objectType`, typed `@vocab` in the Core @context.
    HasObjectType,
    /// `valueList`, the values of a `ListProperty`, a `@list` in the Core @context.
    HasValueList,
    /// `objectList`, the targets of a `ListRelationship`, a `@list` in the Core @context.
    HasObjectList,
    /// `languageMap`, the strings of a `LanguageProperty`, a `@language` map in the Core @context.
    HasLanguageMap,
    /// `json`, the content of a `JsonProperty`, typed `@json` in the Core @context.
    HasJson,
    /// `observedAt`, typed `DateTime` in the Core @context.
    ObservedAt,
    /// `unitCode`.
    UnitCode,
    /// `scope`.
    Scope,
    /// `expiresAt`, typed `DateTime` in the Core @context.
    ExpiresAt,
    /// `location`, the name of the default `GeoProperty`.
    Location,
    /// `coordinates` of a `GeoJSON` geometry, a `@list` in the Core @context.
    Coordinates,
    /// `bbox` of a `GeoJSON` geometry, a `@list` in the Core @context.
    Bbox,
}

impl Core {
    /// The expanded name the Core @context maps the term to.
    #[must_use]
    pub const fn iri(self) -> Iri<&'static str> {
        match self {
            Core::HasValue => HAS_VALUE,
            Core::HasObject => HAS_OBJECT,
            Core::DatasetId => DATASET_ID,
            Core::InstanceId => INSTANCE_ID,
            Core::HasVocab => HAS_VOCAB,
            Core::HasValueType => HAS_VALUE_TYPE,
            Core::HasObjectType => HAS_OBJECT_TYPE,
            Core::HasValueList => HAS_VALUE_LIST,
            Core::HasObjectList => HAS_OBJECT_LIST,
            Core::HasLanguageMap => HAS_LANGUAGE_MAP,
            Core::HasJson => HAS_JSON,
            Core::ObservedAt => OBSERVED_AT,
            Core::UnitCode => UNIT_CODE,
            Core::Scope => SCOPE,
            Core::ExpiresAt => EXPIRES_AT,
            Core::Location => LOCATION,
            Core::Coordinates => COORDINATES,
            Core::Bbox => BBOX,
        }
    }
}

/// How a request names the @context that defines [`TERM`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The document is the first entry of the `@context` of a JSON-LD body, before the Core @context.
    Body,
    /// A `Link` header names a stored copy of the document.
    Link,
}

/// The @context that defines [`TERM`] as a term for a core term.
#[derive(Debug, Clone, Copy)]
pub struct Aliasing<'a> {
    /// The core term the term is for.
    core: Core,
    /// The members of the term definition besides `@id`, as JSON text; empty for the plain form `"t": "<iri>"`.
    members: &'a str,
    /// The members of the @context beside the term, as JSON text, such as a default `@language`; empty for none.
    defaults: &'a str,
}

impl<'a> Aliasing<'a> {
    /// The term for `core` whose definition holds `members` besides `@id`.
    #[must_use]
    pub const fn of(core: Core, members: &'a str) -> Aliasing<'a> {
        Aliasing { core, members, defaults: "" }
    }

    /// The same term in an @context that also holds `defaults`.
    #[must_use]
    pub const fn under_defaults(self, defaults: &'a str) -> Aliasing<'a> {
        Aliasing { defaults, ..self }
    }

    /// The @context document.
    #[must_use]
    pub fn document(self) -> String {
        let iri = self.core.iri();
        let term = if self.members.is_empty() {
            format!(r#""{TERM}": "{iri}""#)
        } else {
            format!(r#""{TERM}": {{"@id": "{iri}", {}}}"#, self.members)
        };
        let members = [self.defaults, term.as_str()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        format!("{{{members}}}")
    }

    /// The two clients that write under the document, one naming it in the body and one through a stored copy, and the
    /// document for a failure message.
    ///
    /// # Errors
    ///
    /// Fails when the document is not an @context or the broker does not store it.
    pub async fn writers(self, broker: &BrokerClient) -> Result<Writers> {
        let document = self.document();
        let body = broker
            .with_context(Context::Multiple(vec![ContextEntry::Inline(document.parse::<InlineContext>()?), core_entry()?]))?
            .with_context_delivery(ContextDelivery::LdJsonBody);
        let stored = HostedContext::add(broker, &Context::Single(ContextEntry::Inline(document.parse::<InlineContext>()?))).await?;
        let link = broker.with_context(Context::Single(stored.entry()?))?;
        Ok(Writers { document, body, link })
    }
}

/// The clients that write under one document.
#[derive(Debug)]
pub struct Writers {
    /// The document, for a failure message.
    document: String,
    /// The client that names the document in the body.
    body: BrokerClient,
    /// The client that names a stored copy of the document by a `Link` header.
    link: BrokerClient,
}

/// Which @contexts a stored value is read under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// The Core @context alone.
    Core,
    /// The Core @context, and the stored @context that defines the term. The Core @context has absolute precedence in
    /// compaction (clause 5.5.7), so both answer the member under the Core key in the Core term's shape.
    CoreAndAliasing,
}

/// What a row writes in a Create Entity, as JSON text.
#[derive(Debug, Clone, Copy)]
pub enum Written<'a> {
    /// The Attribute the probe's Entity carries, written under the probe's attribute name.
    Attribute(&'a str),
    /// A member of the Entity itself, written under `name`.
    Member {
        /// The member's name.
        name: &'a str,
        /// The member's JSON text.
        text: &'a str,
    },
}

/// Where a read looks for what a row wrote, as a member of the Entity Retrieve Entity answers.
#[derive(Debug, Clone, Copy)]
pub enum Place<'a> {
    /// A member of the probe's Attribute, such as `value`, `object` or `datasetId`.
    Attribute(&'a str),
    /// A member of the Entity itself, such as `scope`.
    Entity(&'a str),
}

impl Place<'_> {
    /// The `JSONPath` of the member in a normalized Retrieve Entity answer for `probe`.
    fn path(self, probe: &Probe) -> String {
        match self {
            Place::Attribute(member) => format!("$.{}.{member}", probe.attribute),
            Place::Entity(member) => format!("$.{member}"),
        }
    }
}

/// The probes of one test, numbered from zero, each an Entity alone in its type.
#[derive(Debug)]
pub struct Probes<'a> {
    /// The test's namespace.
    namespace: &'a Namespace,
    /// The number the next probe takes.
    next: usize,
}

impl<'a> Probes<'a> {
    /// The probes of the test that holds `namespace`.
    #[must_use]
    pub const fn new(namespace: &'a Namespace) -> Probes<'a> {
        Probes { namespace, next: 0 }
    }

    /// The next probe.
    ///
    /// # Errors
    ///
    /// Fails when the namespace cannot name the Entity.
    pub fn draw(&mut self) -> Result<Probe> {
        let probe = Probe::numbered(self.namespace, self.next)?;
        self.next += 1;
        Ok(probe)
    }
}

/// The Property `{"type": "Property", "t": <written>}`.
#[must_use]
pub fn property(written: &str) -> String {
    format!(r#"{{"type": "Property", "{TERM}": {written}}}"#)
}

/// A client of `broker` that asks for `application/json` under the Core @context alone.
#[must_use]
pub fn under_core(broker: &BrokerClient) -> BrokerClient {
    broker.with_accept(Accept::new(NgsiLdMediaType::Json))
}

#[cfg(test)]
mod tests {
    use crate::core_term_alias::{Aliasing, Core};
    use googletest::prelude::*;

    #[gtest]
    fn a_term_without_members_is_written_as_its_expanded_name() {
        expect_that!(
            Aliasing::of(Core::HasObject, "").document(),
            eq(r#"{"t": "https://uri.etsi.org/ngsi-ld/hasObject"}"#)
        );
    }

    #[gtest]
    fn a_term_with_members_and_defaults_is_written_after_the_defaults() {
        let document = Aliasing::of(Core::HasValue, r#""@language": null"#)
            .under_defaults(r#""@language": "fr""#)
            .document();
        expect_that!(
            document,
            eq(r#"{"@language": "fr", "t": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@language": null}}"#)
        );
    }
}
