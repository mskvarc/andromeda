//! The body of Create and Update Context Source Registration (ETSI GS CIM 009
//! clauses 5.9.2 and 5.9.3).
//!
//! Both operations read the same members of Table 5.2.9-1, each as a
//! [`Clearable`](andromeda_ngsi_ld_model::clearable::Clearable): a value, the NGSI-LD Null (which clause 5.5.8 lets an update
//! use to delete the member) or absent. A JSON `null` is no value of any member
//! (clause 5.2.1) and is refused as the body is read. The body decodes
//! straight from the request text into the types that own each member's
//! restriction (`NonEmptyText`,
//! `TimeInterval`, `RegistrationManagementInfo`, `DatasetSelector`,
//! `ContextSourceAlias`, `ContextSourceEndpoint`), so a value
//! outside Table 5.2.9-1 fails the decoding, naming the member, as
//! `BadRequestData`. What the body carries beyond Table 5.2.9-1 is the
//! registration's Context Source Properties, held as data (clause 4.9); one
//! written as the NGSI-LD Null deletes the stored property of its name.

use crate::{
    context_source_endpoint::ContextSourceEndpoint,
    csr_member::CsrMember,
    error::RegistrationError,
    geometry::RegistrationGeometry,
    member_presence::{present, required},
    mode_rules::default_operations,
    registration_validation_reason::RegistrationValidationReason,
    store::{create_params::CreateCsrParams, update_fragment::CsrUpdateFragment},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    context_source_alias::ContextSourceAlias,
    context_source_pseudonym::ContextSourcePseudonym,
    dereferenceable_uri::DereferenceableUri,
    duration::Iso8601Duration,
    identifier::Identifier,
    non_empty_text::NonEmptyText,
    scope::path::ScopePath,
    tenant::TenantName,
    time::date_time::NgsiLdDateTime,
};
use andromeda_ngsi_ld_model::{
    clearable::Clearable,
    key_value_pair::KeyValuePair,
    registration::{ContextSourceRegistrationType, forwarding_mode::ForwardingMode, info::RegistrationInfo, operation::CsrOperation},
    registration_management::RegistrationManagementInfo,
    request_body::{Bounding, HeldMembers, RequestBody, read_members_within},
    time_interval::TimeInterval,
};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use indexmap::IndexMap;
use mediatype::MediaTypeBuf;

/// The members a Create or Update Context Source Registration carries.
#[derive(Debug, Default)]
pub struct RegistrationBody {
    /// The identifier the client names the registration by; a creation without
    /// one is given an identifier by the broker (clause 5.9.2.4).
    pub(crate) id: Option<Identifier>,
    /// `type`: cardinality 1 on creation, and what an update may restate.
    pub(crate) type_: Clearable<ContextSourceRegistrationType>,
    /// `registrationName`.
    pub(crate) registration_name: Clearable<NonEmptyText>,
    /// `description`.
    pub(crate) description: Clearable<NonEmptyText>,
    /// `information`: cardinality 1 on creation.
    pub(crate) information: Clearable<Vec<RegistrationInfo>>,
    /// `datasetId`.
    pub(crate) dataset_id: Clearable<Vec<DatasetSelector>>,
    /// `tenant`.
    pub(crate) tenant: Clearable<TenantName>,
    /// `observationInterval`.
    pub(crate) observation_interval: Clearable<TimeInterval>,
    /// `managementInterval`.
    pub(crate) management_interval: Clearable<TimeInterval>,
    /// `location`.
    pub(crate) location: Clearable<RegistrationGeometry>,
    /// `observationSpace`.
    pub(crate) observation_space: Clearable<RegistrationGeometry>,
    /// `operationSpace`.
    pub(crate) operation_space: Clearable<RegistrationGeometry>,
    /// `expiresAt`, read as every instant a request carries (clause 4.6.3).
    pub(crate) expires_at: Clearable<NgsiLdDateTime>,
    /// `endpoint`: cardinality 1 on creation, and an NGSI-LD API root.
    pub(crate) endpoint: Clearable<ContextSourceEndpoint>,
    /// `accept`.
    pub(crate) accept: Clearable<MediaTypeBuf>,
    /// `mode`.
    pub(crate) mode: Clearable<ForwardingMode>,
    /// `operations`.
    pub(crate) operations: Clearable<Vec<CsrOperation>>,
    /// `scope`.
    pub(crate) scope: Clearable<Vec<ScopePath>>,
    /// `refreshRate`.
    pub(crate) refresh_rate: Clearable<Iso8601Duration>,
    /// `management`.
    pub(crate) management: Clearable<RegistrationManagementInfo>,
    /// `contextSourceInfo`.
    pub(crate) context_source_info: Clearable<Vec<KeyValuePair>>,
    /// `contextSourceAlias`, an HTTP token (Table 5.2.9-1). The registration
    /// stores it as a `Via` pseudonym, the grammar a stored alias is read back
    /// with.
    pub(crate) context_source_alias: Clearable<ContextSourceAlias>,
    /// The Context Source Properties (clause 4.9): every member beyond the ones
    /// Table 5.2.9-1 defines, in the order the body wrote them.
    pub(crate) additional_properties: IndexMap<AttributeName, JsonLiteral>,
}

// Decoded straight from the request text by the body's own reading, which
// skips the top-level `@context`.
impl RequestBody for RegistrationBody {
    /// `location`, `observationSpace` and `operationSpace` are each recorded
    /// within the bounds.
    const BOUNDING: Bounding<RegistrationBody> = Bounding::Within(read_members_within);
    const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
}

/// Table 5.2.9-1: `information` is an array of at least one block; an empty
/// array is not allowed.
fn non_empty_information(information: Vec<RegistrationInfo>) -> Result<Vec<RegistrationInfo>, RegistrationError> {
    if information.is_empty() {
        return Err(RegistrationError::Validation(RegistrationValidationReason::InformationMustNotBeEmpty));
    }
    Ok(information)
}

/// The geometry the member `name` holds, as the registration stores it.
///
/// # Errors
///
/// Returns [`RegistrationError::GeometryTooLarge`] for a geometry past the
/// limit the body was read within, which its admission refuses first.
fn stored_geometry(written: Clearable<RegistrationGeometry>, name: CsrMember) -> Result<Clearable<Geometry>, RegistrationError> {
    match written {
        Clearable::Set(written) => written
            .into_geometry()
            .map(Clearable::Set)
            .map_err(|over| RegistrationError::GeometryTooLarge { member: name, over }),
        Clearable::Absent => Ok(Clearable::Absent),
        Clearable::NgsiLdNull => Ok(Clearable::NgsiLdNull),
    }
}

impl RegistrationBody {
    /// The geometries the body writes, by the member that holds each.
    pub(crate) fn geometries(&self) -> impl Iterator<Item = (CsrMember, &RegistrationGeometry)> {
        [
            (CsrMember::Location, &self.location),
            (CsrMember::ObservationSpace, &self.observation_space),
            (CsrMember::OperationSpace, &self.operation_space),
        ]
        .into_iter()
        .filter_map(|(member, written)| match written {
            Clearable::Set(written) => Some((member, written)),
            Clearable::Absent | Clearable::NgsiLdNull => None,
        })
    }

    /// Refuse a creation body that wrote a Context Source Property as the
    /// NGSI-LD Null, which has nothing to delete (clause 5.2.1).
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationValidationReason::PropertyMustNotBeNull`] naming
    /// the first such property.
    pub(crate) fn refuse_ngsi_ld_null_properties(&self) -> Result<(), RegistrationError> {
        match self.additional_properties.iter().find(|(_, value)| value.is_null_sentinel()) {
            Some((name, _)) => Err(RegistrationError::Validation(RegistrationValidationReason::PropertyMustNotBeNull {
                name: name.clone(), // clone: the error outlives the borrowed property name the body keeps.
            })),
            None => Ok(()),
        }
    }

    /// The input one Create Context Source Registration writes (clause 5.9.2),
    /// the members the body carries read as the registration stores them.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationValidationReason::MemberRequired`] for a missing
    /// `type`, `endpoint` or `information` (Table 5.2.9-1 gives them cardinality
    /// 1), [`RegistrationValidationReason::MemberMustNotBeNull`] for a member
    /// written as the NGSI-LD Null, and [`RegistrationValidationReason::InformationMustNotBeEmpty`]
    /// for an empty `information`.
    pub(crate) fn into_create_params(self) -> Result<CreateCsrParams, RegistrationError> {
        let RegistrationBody {
            id: _,
            type_,
            registration_name,
            description,
            information,
            dataset_id,
            tenant,
            observation_interval,
            management_interval,
            location,
            observation_space,
            operation_space,
            expires_at,
            endpoint,
            accept,
            mode,
            operations,
            scope,
            refresh_rate,
            management,
            context_source_info,
            context_source_alias,
            additional_properties,
        } = self;
        required(type_, CsrMember::Type)?;
        let information = non_empty_information(required(information, CsrMember::Information)?)?;
        // Table 5.2.9-1: absent `mode` is `inclusive`. The mode is read before
        // `operations` because it decides which default set applies to it.
        let mode = present(mode, CsrMember::Mode)?.unwrap_or_default();
        // The effective value is what gets stored, so retrieval and routing read
        // the same thing the admission check saw.
        let operations = present(operations, CsrMember::Operations)?.unwrap_or_else(|| default_operations(mode).to_vec());
        Ok(CreateCsrParams {
            registration_name: present(registration_name, CsrMember::RegistrationName)?,
            description: present(description, CsrMember::Description)?,
            information,
            dataset_id: present(dataset_id, CsrMember::DatasetId)?,
            tenant: present(tenant, CsrMember::Tenant)?,
            observation_interval: present(observation_interval, CsrMember::ObservationInterval)?,
            management_interval: present(management_interval, CsrMember::ManagementInterval)?,
            location: present(stored_geometry(location, CsrMember::Location)?, CsrMember::Location)?,
            observation_space: present(stored_geometry(observation_space, CsrMember::ObservationSpace)?, CsrMember::ObservationSpace)?,
            operation_space: present(stored_geometry(operation_space, CsrMember::OperationSpace)?, CsrMember::OperationSpace)?,
            expires_at: present(expires_at.map(NgsiLdDateTime::get), CsrMember::ExpiresAt)?,
            endpoint: required(endpoint.map(DereferenceableUri::from), CsrMember::Endpoint)?,
            accept: present(accept, CsrMember::Accept)?,
            mode,
            operations,
            scope: present(scope, CsrMember::Scope)?,
            refresh_rate: present(refresh_rate, CsrMember::RefreshRate)?,
            management: present(management, CsrMember::Management)?,
            context_source_info: present(context_source_info, CsrMember::ContextSourceInfo)?,
            context_source_alias: present(context_source_alias.map(ContextSourcePseudonym::from), CsrMember::ContextSourceAlias)?,
            additional_properties,
        })
    }

    /// The fragment one Update Context Source Registration applies (clauses
    /// 5.9.3 and 5.5.8).
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationValidationReason::MemberMustNotBeNull`] for a
    /// `type`, `information`, `endpoint` or `mode` written as the NGSI-LD Null,
    /// which clause 5.5.8 does not let an update delete, and
    /// [`RegistrationValidationReason::InformationMustNotBeEmpty`] for an empty
    /// `information`.
    pub(crate) fn into_update_fragment(self) -> Result<CsrUpdateFragment, RegistrationError> {
        let RegistrationBody {
            id: _,
            type_,
            registration_name,
            description,
            information,
            dataset_id,
            tenant,
            observation_interval,
            management_interval,
            location,
            observation_space,
            operation_space,
            expires_at,
            endpoint,
            accept,
            mode,
            operations,
            scope,
            refresh_rate,
            management,
            context_source_info,
            context_source_alias,
            additional_properties,
        } = self;
        // A fragment may omit `type`, but one it carries has to be the
        // registration type, which its reading has already checked (clause 5.2.9).
        present(type_, CsrMember::Type)?;
        Ok(CsrUpdateFragment {
            registration_name,
            description,
            information: present(information, CsrMember::Information)?.map(non_empty_information).transpose()?,
            dataset_id,
            tenant,
            observation_interval,
            management_interval,
            location: stored_geometry(location, CsrMember::Location)?,
            observation_space: stored_geometry(observation_space, CsrMember::ObservationSpace)?,
            operation_space: stored_geometry(operation_space, CsrMember::OperationSpace)?,
            expires_at: expires_at.map(NgsiLdDateTime::get),
            endpoint: present(endpoint.map(DereferenceableUri::from), CsrMember::Endpoint)?,
            accept,
            mode: present(mode, CsrMember::Mode)?,
            operations,
            scope,
            refresh_rate,
            management,
            context_source_info,
            context_source_alias: context_source_alias.map(ContextSourcePseudonym::from),
            additional_properties,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        csr_member::CsrMember,
        error::RegistrationError,
        geometry::admit_registration_geometries,
        registration_body::RegistrationBody,
        store::create_params::CreateCsrParams,
    };
    use andromeda_ngsi_ld_geometry::{
        geojson::GeometryError,
        geometry::Geometry,
        geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
        geometry_type::GeometryType,
        member_naming::MemberNaming,
        typed_geometry_refusal::TypedGeometryRefusal,
        written_geometry::WrittenGeometry,
    };
    use andromeda_ngsi_ld_lexicon::{
        context_source_pseudonym::ContextSourcePseudonym,
        dereferenceable_uri::DereferenceableUri,
        identifier::Identifier,
        time::rendering::instant_text,
    };
    use andromeda_ngsi_ld_model::{
        attribute::{
            geo_property_value::GeoPropertyValue,
            instance::{Attribute, AttributeValue},
            value_member::ValueMember,
        },
        clearable::Clearable,
        entity::Entity,
        registration::operation::CsrOperation,
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
    };
    use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, value_census::JsonValueLimit};
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::{ContainerTerms, TermContainer},
        context_terms::ContextTerms,
        core_term_aliases::CoreTermAliases,
        expansion_key_terms::ExpansionKeyTerms,
    };
    use serde::de::DeserializeSeed;
    use sonic_rs::{JsonValueMutTrait, Value, json};
    use std::num::NonZeroUsize;

    fn baseline() -> Value {
        json!({
            "type": "ContextSourceRegistration",
            "endpoint": "https://source.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}]
        })
    }

    fn with(member: &str, value: Value) -> Value {
        let mut payload = baseline();
        payload[member] = value;
        payload
    }

    /// The body `document` is as a request carrying it as text.
    fn body_of(document: &Value) -> Result<RegistrationBody, sonic_rs::Error> {
        RegistrationBody::from_request_text(document.to_string().as_bytes(), ContextReading::keyword_spellings())
    }

    fn create_of(document: &Value) -> Result<CreateCsrParams, String> {
        body_of(document)
            .map_err(|error| error.to_string())?
            .into_create_params()
            .map_err(|error| error.to_string())
    }

    #[test]
    fn create_materialises_the_clause_4_20_default_operation_group() {
        let params = create_of(&baseline()).expect("valid registration");
        pretty_assertions::assert_eq!(params.operations, vec![CsrOperation::FederationOps]);
    }

    #[test]
    fn create_preserves_an_explicit_operation_subset() {
        let params = create_of(&with("operations", json!(["retrieveEntity", "queryEntity"]))).expect("valid registration");
        pretty_assertions::assert_eq!(params.operations, vec![CsrOperation::RetrieveEntity, CsrOperation::QueryEntity]);
    }

    #[test]
    fn create_requires_type_endpoint_and_information() {
        for member in ["type", "endpoint", "information"] {
            let mut payload = baseline();
            payload.as_object_mut().expect("object").remove(&member);
            assert!(create_of(&payload).is_err(), "missing {member} must be rejected");
        }
    }

    #[test]
    fn create_rejects_every_member_outside_table_5_2_9_1() {
        for (member, value) in [
            ("type", json!("Foo")),
            ("endpoint", json!("###not a uri###")),
            ("information", json!([])),
            ("information", json!([{}])),
            ("information", json!([{"entities": []}])),
            ("information", json!([{"propertyNames": []}])),
            ("information", json!([{"relationshipNames": []}])),
            ("information", json!([{"entities": [{"id": "urn:ngsi-ld:Vehicle:V1"}]}])),
            ("information", json!([{"entities": [{"type": "Vehicle", "id": "not a uri"}]}])),
            ("information", json!([{"entities": [{"type": "Vehicle", "idPattern": "[unterminated"}]}])),
            ("contextSourceAlias", json!("")),
            ("description", json!("")),
            ("registrationName", json!("")),
            ("datasetId", json!(["not a uri"])),
            ("expiresAt", json!("not-a-date")),
            ("expiresAt", json!("2099-03-04T05:06:07.123456789Z")),
            ("expiresAt", json!("2099-03-04T05:06:07.1234567Z")),
            ("location", json!({"type": "Point", "coordinates": "nope"})),
            ("observationSpace", json!({"type": "Polygon", "coordinates": 5})),
            ("operationSpace", json!({"type": "Point"})),
            ("mode", json!("foo")),
            ("operations", json!(["notAnOperation"])),
            ("refreshRate", json!("5 minutes")),
            ("managementInterval", json!({"endAt": "2030-01-01T00:00:00Z"})),
            (
                "observationInterval",
                json!({"startAt": "2030-01-01T00:00:00Z", "endAt": "2020-01-01T00:00:00Z"}),
            ),
            ("management", json!({"cacheDuration": "10s"})),
            ("management", json!({"cooldown": 0})),
            ("management", json!({"cooldown": -5})),
            ("management", json!({"timeout": 0})),
            ("management", json!({"timeout": -1})),
            ("registrationName", Value::new_null()),
            ("scope", Value::new_null()),
            ("location", Value::new_null()),
            ("customThing", Value::new_null()),
        ] {
            assert!(create_of(&with(member, value.clone())).is_err(), "{member} = {value} must be rejected");
        }
    }

    #[test]
    fn create_accepts_every_valid_optional_member() {
        let mut payload = baseline();
        payload["datasetId"] = json!(["urn:ngsi-ld:ds:1", "@none"]);
        payload["management"] = json!({"localOnly": true, "timeout": 3000, "cooldown": 500, "cacheDuration": "PT10S"});
        payload["managementInterval"] = json!({"startAt": "2020-01-01T00:00:00Z"});
        payload["refreshRate"] = json!("PT5M");
        payload["expiresAt"] = json!("2099-03-04T05:06:07.123456Z");
        payload["scope"] = json!(["/Madrid/Gardens"]);
        payload["contextSourceAlias"] = json!("broker-alias-x");
        payload["location"] = json!({"type": "Point", "coordinates": [1.0, 2.0]});
        payload["customThing"] = json!({"kept": true});
        payload["status"] = json!("ok");
        let params = create_of(&payload).expect("valid registration");
        pretty_assertions::assert_eq!(params.dataset_id.as_ref().map(Vec::len), Some(2));
        assert!(params.management.is_some());
        pretty_assertions::assert_eq!(params.expires_at.map(instant_text), Some(String::from("2099-03-04T05:06:07.123456Z")));
        assert!(params.location.is_some());
        assert!(params.management_interval.is_some_and(|interval| interval.end_at.is_none()));
        let extras: Vec<(&str, &str)> = params.additional_properties.iter().map(|(name, value)| (name.as_str(), value.text())).collect();
        pretty_assertions::assert_eq!(
            extras,
            vec![("customThing", r#"{"kept":true}"#)],
            "a read-only member is no Context Source Property"
        );
    }

    /// Clause 5.2.9: a member the specification does not define is data, and
    /// keeps the order the body wrote it in.
    #[test]
    fn the_unknown_members_of_a_body_are_carried_in_the_order_written() {
        let body = RegistrationBody::from_request_text(
            br#"{"type": "ContextSourceRegistration", "zeta": 1, "endpoint": "https://source.example.org", "alpha": {"b": [1.50]}, "information": [{"propertyNames": ["speed"]}]}"#, ContextReading::keyword_spellings(),
        )
        .expect("a body");
        let extras: Vec<(&str, &str)> = body.additional_properties.iter().map(|(name, value)| (name.as_str(), value.text())).collect();
        // The numbers of a literal are spelled the canonical way.
        pretty_assertions::assert_eq!(extras, vec![("zeta", "1"), ("alpha", r#"{"b":[1.5]}"#)]);
    }

    /// A top-level `@context` names the context and is no member of the body.
    #[test]
    fn a_top_level_context_is_no_context_source_property() {
        let body = RegistrationBody::from_request_text(
            br#"{"@context": "https://example.org/ctx", "type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}]}"#, ContextReading::keyword_spellings(),
        )
        .expect("a body");
        assert!(body.additional_properties.is_empty());
    }

    /// Clauses 4.4 and 5.5.7: a registration spelling `type`, `id` and the
    /// type of an entity selector as `@type` and `@id`, or under the terms a
    /// context aliases them with, reads as the plain spelling.
    #[test]
    fn a_registration_spelled_with_keywords_or_aliases_reads_as_spelled_plainly() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("kind", "type");
        aliases.alias("ident", "id");
        let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
        let rendered = |text: &str, reading: ContextReading<'_>| {
            format!(
                "{:?}",
                RegistrationBody::from_request_text(text.as_bytes(), reading).expect("a registration body")
            )
        };
        let plain = rendered(
            r#"{"type": "ContextSourceRegistration", "id": "urn:ngsi-ld:ContextSourceRegistration:1", "endpoint": "https://source.example.org", "information": [{"entities": [{"type": "Vehicle"}]}]}"#,
            ContextReading::keyword_spellings(),
        );
        let keywords = rendered(
            r#"{"@type": "ContextSourceRegistration", "@id": "urn:ngsi-ld:ContextSourceRegistration:1", "endpoint": "https://source.example.org", "information": [{"entities": [{"@type": "Vehicle"}]}]}"#,
            ContextReading::keyword_spellings(),
        );
        let spelled_by_aliases = rendered(
            r#"{"kind": "ContextSourceRegistration", "ident": "urn:ngsi-ld:ContextSourceRegistration:1", "endpoint": "https://source.example.org", "information": [{"entities": [{"kind": "Vehicle"}]}]}"#,
            terms.reading(),
        );
        pretty_assertions::assert_eq!(keywords, plain);
        pretty_assertions::assert_eq!(spelled_by_aliases, plain);
    }

    /// Clauses 4.4, 4.7.1 and 5.5.7 with Table 5.2.9-1: a registration's
    /// geometry reads its type written `type`, `@type` or under a term the
    /// context aliases to `@type`; a term no context defines is no type.
    #[test]
    fn a_registration_geometry_reads_its_type_in_every_spelling() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("tps", "type");
        let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
        let mut payload = baseline();
        payload["location"] = json!({"@type": "Point", "coordinates": [1.5, 2.5]});
        payload["observationSpace"] = json!({"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 4], [0, 0]]]});
        payload["operationSpace"] = json!({"tps": "Point", "coordinates": [3.5, 4.5]});
        let params = RegistrationBody::from_request_text(payload.to_string().as_bytes(), terms.reading())
            .expect("a registration body")
            .into_create_params()
            .expect("valid registration");
        let geometries = [params.location, params.observation_space, params.operation_space].map(|geometry| {
            geometry.map(|geometry| {
                sonic_rs::to_string(&geometry)
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("the geometry renders")
            })
        });
        pretty_assertions::assert_eq!(
            geometries,
            [
                Some(json!({"type": "Point", "coordinates": [1.5, 2.5]})),
                Some(json!({"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 4], [0, 0]]]})),
                Some(json!({"type": "Point", "coordinates": [3.5, 4.5]})),
            ]
        );
        let refusal = body_of(&payload).expect_err("no type is read under a term no context defines");
        pretty_assertions::assert_eq!(JsonErrorText::without_position(&refusal).to_string(), GeometryError::MissingType.to_string());
    }

    /// Clauses 4.4 and 5.9.3: an update reads a geometry whose type is written
    /// `@type`.
    #[test]
    fn a_registration_update_reads_a_geometry_type_written_as_the_keyword_spelling() {
        let fragment = body_of(&json!({"location": {"@type": "Point", "coordinates": [1.5, 2.5]}}))
            .expect("a body")
            .into_update_fragment()
            .expect("valid fragment");
        pretty_assertions::assert_eq!(
            fragment.location.as_set().map(|geometry| sonic_rs::to_string(&geometry)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the geometry renders")),
            Some(json!({"type": "Point", "coordinates": [1.5, 2.5]}))
        );
    }

    /// The JSON text `geometry` written as the `location` of a creation body
    /// and of an update fragment, each read through `reading`: the geometry
    /// each stores, or the message of its refusal.
    fn location_read(geometry: &str, reading: ContextReading<'_>) -> [Result<Geometry, String>; 2] {
        let creation = format!(
            r#"{{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{{"entities": [{{"type": "https://example.org/Vehicle"}}]}}], "location": {geometry}}}"#
        );
        let created = RegistrationBody::from_request_text(creation.as_bytes(), reading)
            .map_err(|error| JsonErrorText::without_position(&error).to_string())
            .and_then(|body| body.into_create_params().map_err(|error| error.to_string()))
            .map(|params| params.location.expect("a creation stores its location"));
        let updated = RegistrationBody::from_request_text(format!(r#"{{"location": {geometry}}}"#).as_bytes(), reading)
            .map_err(|error| JsonErrorText::without_position(&error).to_string())
            .and_then(|body| body.into_update_fragment().map_err(|error| error.to_string()))
            .map(|fragment| fragment.location.as_set().cloned().expect("a fragment sets its location"));
        [created, updated]
    }

    /// The JSON text `geometry` read as a geometry of an NGSI-LD document.
    fn document_geometry(geometry: &str) -> Result<Geometry, TypedGeometryRefusal> {
        let mut reader = sonic_rs::Deserializer::from_str(geometry);
        WrittenGeometry::within(None, MemberNaming::NgsiLdDocument)
            .deserialize(&mut reader)
            .expect("read to its end")
            .into_typed()
    }

    /// The geometry an Entity's `location` holds when its `GeoProperty` value
    /// is the JSON text `geometry`, read from a request body through
    /// `reading`.
    fn geo_property_geometry(geometry: &str, reading: ContextReading<'_>) -> Geometry {
        let entity = format!(r#"{{"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "location": {{"type": "GeoProperty", "value": {geometry}}}}}"#);
        let entity = Entity::<AttributeValue>::from_request_text(entity.as_bytes(), reading).expect("an entity");
        let Some(AttributeValue::Single(instance)) = entity.location else {
            panic!("one location instance");
        };
        let Attribute::GeoProperty(property) = *instance else {
            panic!("a GeoProperty location");
        };
        let ValueMember::Read(GeoPropertyValue::Geometry(geometry)) = property.value else {
            panic!("a geometry value");
        };
        geometry
    }

    /// The foreign members of `geometry`, by name, with the JSON each holds.
    fn foreign_members(geometry: &Geometry) -> Vec<(String, String)> {
        geometry.members().map_or_default(|members| {
            members
                .foreign()
                .iter()
                .map(|(name, value)| (name.to_string(), value.text().to_owned()))
                .collect()
        })
    }

    /// IETF RFC 7946 section 6.1 with clause 4.7.2: a foreign member of a
    /// registration geometry is data, kept as written whatever the container
    /// of its term, while the container of a `@set` alias of `@type` is undone
    /// (JSON-LD 1.1 section 4.6).
    #[test]
    fn a_registration_geometry_foreign_member_under_an_attribute_set_term_reads_as_written() {
        let mut tag_set = ContainerTerms::none();
        tag_set.contain("tags", TermContainer::Set);
        let tags = ContextTerms::new(CoreTermAliases::keyword_spellings().clone(), tag_set, ExpansionKeyTerms::core().clone());
        for read in location_read(r#"{"type": "Point", "coordinates": [1, 2], "tags": ["a"]}"#, tags.reading()) {
            pretty_assertions::assert_eq!(foreign_members(&read.expect("a point")), vec![("tags".to_owned(), r#"["a"]"#.to_owned())]);
        }
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("tps", "type");
        let mut type_set = ContainerTerms::none();
        type_set.contain("tps", TermContainer::Set);
        let types = ContextTerms::new(aliases.clone(), type_set, ExpansionKeyTerms::core().clone());
        for read in location_read(r#"{"tps": ["Point"], "coordinates": [1, 2]}"#, types.reading()) {
            pretty_assertions::assert_eq!(read.map(|geometry| geometry.form().geometry_type()), Ok(GeometryType::Point));
        }
        let mut both_sets = ContainerTerms::none();
        both_sets.contain("tps", TermContainer::Set);
        both_sets.contain("tags", TermContainer::Set);
        let both = ContextTerms::new(aliases, both_sets, ExpansionKeyTerms::core().clone());
        for read in location_read(r#"{"tps": ["Point"], "coordinates": [1, 2], "tags": ["a"]}"#, both.reading()) {
            let geometry = read.expect("a point");
            pretty_assertions::assert_eq!(geometry.form().geometry_type(), GeometryType::Point);
            pretty_assertions::assert_eq!(foreign_members(&geometry), vec![("tags".to_owned(), r#"["a"]"#.to_owned())]);
        }
    }

    /// A context aliasing `ident` to `id` and `tps` to `type`, under which a
    /// geometry is read through the typed-member reading rather than as
    /// written.
    fn aliasing_terms() -> ContextTerms {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("ident", "id");
        aliases.alias("tps", "type");
        ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
    }

    /// Clauses 4.5.0, 5.2.1 and 5.5.8 with clause 4.4: under the Core
    /// @context and under one aliasing `id` and `type`, a registration
    /// geometry refuses a JSON `null`, an update reads the NGSI-LD Null, bare
    /// or as a value object, as the deletion of the member, and an alias of
    /// `@id` names the geometry's foreign member `id`.
    #[test]
    fn a_registration_geometry_reads_nulls_and_an_alias_of_id_alike_under_an_aliasing_context() {
        let aliasing = aliasing_terms();
        let members = ["location", "observationSpace", "operationSpace"];
        for reading in [ContextReading::keyword_spellings(), aliasing.reading()] {
            for member in members {
                assert!(
                    RegistrationBody::from_request_text(with(member, Value::new_null()).to_string().as_bytes(), reading).is_err(),
                    "{member} on create"
                );
                assert!(
                    RegistrationBody::from_request_text(json!({ member: null }).to_string().as_bytes(), reading).is_err(),
                    "{member} on update"
                );
                for deletion in [json!("urn:ngsi-ld:null"), json!({"@value": "urn:ngsi-ld:null"})] {
                    let fragment = RegistrationBody::from_request_text(json!({ member: deletion }).to_string().as_bytes(), reading)
                        .expect("a body")
                        .into_update_fragment()
                        .expect("valid fragment");
                    pretty_assertions::assert_eq!(
                        [&fragment.location, &fragment.observation_space, &fragment.operation_space].map(Clearable::is_ngsi_ld_null),
                        members.map(|deleted| deleted == member),
                        "{member}: {deletion}"
                    );
                }
            }
        }
        for read in location_read(r#"{"type": "Point", "coordinates": [1, 2], "ident": "urn:x"}"#, aliasing.reading()) {
            pretty_assertions::assert_eq!(foreign_members(&read.expect("a point")), vec![("id".to_owned(), r#""urn:x""#.to_owned())]);
        }
    }

    /// Clauses 4.4 and 5.5.7: a registration geometry holding a JSON-LD
    /// keyword other than `@type` and `@id` is refused naming it, with the
    /// refusal a geometry of an NGSI-LD document holding it is given. An
    /// object holding `@value` is a value object (JSON-LD 1.1 section 9.5),
    /// refused as one.
    #[test]
    fn a_registration_geometry_holding_another_json_ld_keyword_is_refused_naming_it() {
        let aliasing = aliasing_terms();
        for (geometry, named) in [
            (r#"{"type": "Point", "coordinates": [1.5, 2.5], "@index": "a"}"#, "@index"),
            (r#"{"@type": "Point", "coordinates": [1.5, 2.5], "@graph": []}"#, "@graph"),
            (r#"{"type": "Point", "coordinates": [1.5, 2.5], "@list": [1]}"#, "@list"),
        ] {
            let refusal = document_geometry(geometry).expect_err("a keyword is refused");
            assert!(
                matches!(&refusal, TypedGeometryRefusal::JsonLdKeyword { keyword } if AsRef::<str>::as_ref(keyword) == named),
                "{geometry}: {refusal:?}"
            );
            for reading in [ContextReading::keyword_spellings(), aliasing.reading()] {
                for read in location_read(geometry, reading) {
                    pretty_assertions::assert_eq!(read.expect_err("the keyword is refused"), refusal.to_string(), "{geometry}");
                }
            }
        }
    }

    /// A geometry naming its `type`, or its member `id`, in two of its
    /// spellings (clause 4.4 and JSON-LD 1.1 section 4.1.6) reads the one
    /// written last, as a `GeoProperty` value written the same way under the
    /// same @context does.
    #[test]
    fn a_registration_geometry_reads_a_member_written_twice_as_a_geo_property_does() {
        let aliasing = aliasing_terms();
        let core_spellings = [
            (r#"{"type": "LineString", "@type": "Point", "coordinates": [1, 2]}"#, None),
            (r#"{"@type": "LineString", "type": "Point", "coordinates": [1, 2]}"#, None),
            (
                r#"{"type": "Point", "coordinates": [1, 2], "id": "urn:ngsi-ld:Geometry:1", "@id": "urn:ngsi-ld:Geometry:2"}"#,
                Some(r#""urn:ngsi-ld:Geometry:2""#),
            ),
            (
                r#"{"type": "Point", "coordinates": [1, 2], "@id": "urn:ngsi-ld:Geometry:1", "id": "urn:ngsi-ld:Geometry:2"}"#,
                Some(r#""urn:ngsi-ld:Geometry:2""#),
            ),
        ];
        let alias_spellings = [
            (r#"{"tps": "LineString", "@type": "Point", "coordinates": [1, 2]}"#, None),
            (
                r#"{"type": "Point", "coordinates": [1, 2], "@id": "urn:ngsi-ld:Geometry:1", "ident": "urn:ngsi-ld:Geometry:2"}"#,
                Some(r#""urn:ngsi-ld:Geometry:2""#),
            ),
        ];
        let cases = core_spellings
            .into_iter()
            .flat_map(|case| [(case, ContextReading::keyword_spellings()), (case, aliasing.reading())])
            .chain(alias_spellings.into_iter().map(|case| (case, aliasing.reading())));
        for ((geometry, foreign), reading) in cases {
            let expected = geo_property_geometry(geometry, reading);
            pretty_assertions::assert_eq!(expected.form().geometry_type(), GeometryType::Point, "{geometry}");
            pretty_assertions::assert_eq!(
                foreign_members(&expected),
                foreign.map(|id| ("id".to_owned(), id.to_owned())).into_iter().collect::<Vec<_>>(),
                "{geometry}"
            );
            for read in location_read(geometry, reading) {
                pretty_assertions::assert_eq!(read.as_ref(), Ok(&expected), "{geometry}");
            }
        }
    }

    /// The three geometries the string tests write: a Polygon with a `bbox`,
    /// a string, an object and an array foreign member and an `id`, a Point
    /// with a `bbox` and a number foreign member, and a `LineString` with an
    /// `id`.
    fn written_geometries() -> [Value; 3] {
        [
            json!({
                "type": "Polygon",
                "coordinates": [[[13.3, 52.4], [13.5, 52.4], [13.5, 52.6], [13.3, 52.6], [13.3, 52.4]]],
                "bbox": [13.3, 52.4, 13.5, 52.6],
                "title": "gate",
                "survey": {"by": "drone"},
                "tags": ["north", "gate"],
                "id": "urn:ngsi-ld:Geometry:gate"
            }),
            json!({"type": "Point", "coordinates": [1.5, 2.5], "bbox": [1.5, 2.5, 1.5, 2.5], "rank": 7}),
            json!({"type": "LineString", "coordinates": [[0, 0], [1, 1]], "id": "urn:ngsi-ld:Geometry:track"}),
        ]
    }

    /// The geometries a creation body and an update fragment store when they
    /// write `location`, `observationSpace` and `operationSpace` as `written`,
    /// each read through `reading`.
    fn stored_geometries(written: &[Value; 3], reading: ContextReading<'_>) -> [[Option<Geometry>; 3]; 2] {
        let mut creation = baseline();
        let mut fragment = json!({});
        for (member, value) in [CsrMember::Location, CsrMember::ObservationSpace, CsrMember::OperationSpace]
            .into_iter()
            .zip(written)
        {
            creation[member.key()] = value.clone();
            fragment[member.key()] = value.clone();
        }
        let params = RegistrationBody::from_request_text(creation.to_string().as_bytes(), reading)
            .expect("a creation body")
            .into_create_params()
            .expect("valid registration");
        let update = RegistrationBody::from_request_text(fragment.to_string().as_bytes(), reading)
            .expect("an update body")
            .into_update_fragment()
            .expect("valid fragment");
        [
            [params.location, params.observation_space, params.operation_space],
            [update.location, update.observation_space, update.operation_space].map(|geometry| geometry.as_set().cloned()),
        ]
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.7.2 with clause 4.7.1 and Table
    /// 5.2.9-1: each geometry of a registration written as the JSON string
    /// encoding it, bare or as a value object, is stored on creation and on
    /// update as the geometry the object is stored as, `bbox`, foreign members
    /// and `id` included, and as an Entity's `GeoProperty` reads the same
    /// string, under the Core @context and under one aliasing `type` and `id`.
    #[test]
    fn a_registration_geometry_written_as_a_string_is_stored_as_the_object_it_encodes() {
        let aliasing = aliasing_terms();
        let objects = written_geometries();
        for reading in [ContextReading::keyword_spellings(), aliasing.reading()] {
            let expected = stored_geometries(&objects, reading);
            for spelled in [
                |text: String| json!(text),
                |text: String| json!({"@value": text}),
                |text: String| json!({"@value": text, "@language": "fr"}),
            ] {
                let written = objects.clone().map(|object| spelled(object.to_string()));
                let stored = stored_geometries(&written, reading);
                pretty_assertions::assert_eq!(stored, expected, "{written:?}");
                for (value, geometry) in written.iter().zip(&stored[0]) {
                    pretty_assertions::assert_eq!(Some(geo_property_geometry(&value.to_string(), reading)), *geometry, "{value}");
                }
            }
        }
    }

    /// Clause 4.7.2 parses the string as IETF RFC 7946 JSON, inside which no
    /// @context applies: under a context aliasing `type` and `id`, a string
    /// spelling its type under the alias encodes no type, and a member under
    /// the alias of `id` is a foreign member of that name, as in a
    /// `GeoProperty` value.
    #[test]
    fn a_registration_geometry_string_names_its_members_as_written() {
        let aliasing = aliasing_terms();
        let aliased_type = json!(json!({"tps": "Point", "coordinates": [1, 2]}).to_string()).to_string();
        for read in location_read(&aliased_type, aliasing.reading()) {
            pretty_assertions::assert_eq!(read.expect_err("no type"), GeometryError::MissingType.to_string());
        }
        let aliased_id = json!(json!({"type": "Point", "coordinates": [1, 2], "ident": "urn:x"}).to_string()).to_string();
        let expected = geo_property_geometry(&aliased_id, aliasing.reading());
        pretty_assertions::assert_eq!(foreign_members(&expected), vec![("ident".to_owned(), r#""urn:x""#.to_owned())]);
        for read in location_read(&aliased_id, aliasing.reading()) {
            pretty_assertions::assert_eq!(read.as_ref(), Ok(&expected));
        }
    }

    /// Clause 5.2.9: the registration identifier is a URI no longer than an
    /// identifier may be, and the refusal names the member.
    #[test]
    fn a_registration_id_past_the_identifier_limit_is_refused() {
        let prefix = "urn:ngsi-ld:ContextSourceRegistration:";
        let id = format!("{prefix}{}", "a".repeat(1025 - prefix.len()));
        let error = body_of(&with("id", json!(id))).expect_err("an over-long id");
        assert!(error.to_string().contains("1025 bytes"), "{error}");
    }

    #[test]
    fn a_registration_id_within_the_limit_is_read_verbatim() {
        let body = body_of(&with("id", json!("urn:ngsi-ld:ContextSourceRegistration:1"))).expect("a body");
        pretty_assertions::assert_eq!(body.id.as_ref().map(Identifier::as_str), Some("urn:ngsi-ld:ContextSourceRegistration:1"));
    }

    /// Every optional member of Table 5.2.9-1, beside whether its data type
    /// is an array.
    const DELETABLE_MEMBERS: [(&str, bool); 17] = [
        ("registrationName", false),
        ("description", false),
        ("datasetId", true),
        ("tenant", false),
        ("observationInterval", false),
        ("managementInterval", false),
        ("location", false),
        ("observationSpace", false),
        ("operationSpace", false),
        ("expiresAt", false),
        ("accept", false),
        ("operations", true),
        ("scope", true),
        ("refreshRate", false),
        ("management", false),
        ("contextSourceInfo", true),
        ("contextSourceAlias", false),
    ];

    /// Clause 5.2.1: a creation body refuses a Context Source Property written
    /// as the NGSI-LD Null.
    #[test]
    fn create_refuses_a_context_source_property_written_as_the_ngsi_ld_null() {
        let body = body_of(&with("custom", json!("urn:ngsi-ld:null"))).expect("a body");
        let refusal = body.refuse_ngsi_ld_null_properties().expect_err("the Null on create");
        assert!(refusal.to_string().contains("custom"), "{refusal}");
        assert!(
            body_of(&with("custom", json!({"kept": true})))
                .expect("a body")
                .refuse_ngsi_ld_null_properties()
                .is_ok()
        );
    }

    #[test]
    fn update_distinguishes_absent_deleted_and_present_members() {
        let fragment = body_of(&json!({"description": "urn:ngsi-ld:null", "management": {"timeout": 10}}))
            .expect("a body")
            .into_update_fragment()
            .expect("valid fragment");
        assert!(fragment.description.is_ngsi_ld_null());
        assert!(fragment.registration_name.is_absent());
        assert!(matches!(fragment.management, Clearable::Set(_)));
    }

    /// Clauses 4.5.0 and 5.5.8: the NGSI-LD Null deletes every optional member
    /// whatever its data type, an array member also as an array holding the
    /// Null alone.
    #[test]
    fn update_deletes_every_optional_member_written_as_the_ngsi_ld_null() {
        for (member, array) in DELETABLE_MEMBERS {
            let spellings = if array {
                vec![json!("urn:ngsi-ld:null"), json!(["urn:ngsi-ld:null"])]
            } else {
                vec![json!("urn:ngsi-ld:null")]
            };
            for spelling in spellings {
                let fragment = body_of(&json!({ member: spelling }))
                    .expect("a body")
                    .into_update_fragment()
                    .expect("valid fragment");
                assert!(!fragment.is_empty(), "{member} = {spelling}");
                pretty_assertions::assert_eq!(format!("{fragment:?}").matches("NgsiLdNull").count(), 1, "{member} = {spelling}");
            }
        }
    }

    /// Clause 5.2.1: no member admits a JSON `null`, on create or on update,
    /// a Context Source Property included.
    #[test]
    fn a_json_null_is_refused_on_every_member() {
        for (member, _) in DELETABLE_MEMBERS.into_iter().chain([
            ("type", false),
            ("information", true),
            ("endpoint", false),
            ("mode", false),
            ("id", false),
            ("custom", false),
        ]) {
            assert!(body_of(&json!({ member: null })).is_err(), "{member}");
            assert!(body_of(&with(member, Value::new_null())).is_err(), "{member}");
        }
    }

    /// Clause 5.2.1: a creation body has nothing to delete, so the NGSI-LD Null
    /// is refused on every member.
    #[test]
    fn create_refuses_the_ngsi_ld_null_on_every_member() {
        for (member, _) in DELETABLE_MEMBERS {
            let refusal = create_of(&with(member, json!("urn:ngsi-ld:null"))).expect_err("the Null on create");
            assert!(refusal.contains("must not be the NGSI-LD Null"), "{member}: {refusal}");
        }
    }

    #[test]
    fn update_rejects_a_member_outside_its_restriction() {
        for member in [
            json!({"management": {"timeout": 0}}),
            json!({"description": ""}),
            json!({"information": [{"entities": []}]}),
            json!({"information": []}),
            json!({"type": "Subscription"}),
        ] {
            let refused = body_of(&member)
                .map_err(|error| error.to_string())
                .and_then(|body| body.into_update_fragment().map_err(|error| error.to_string()));
            assert!(refused.is_err(), "{member} must be rejected");
        }
    }

    /// Table 5.2.9-1 makes `contextSourceAlias` an IETF RFC 7230 pseudonym,
    /// which is a token, so a host and port, a path, a user part or a quoted
    /// string is refused on create and on update.
    #[test]
    fn a_context_source_alias_outside_the_token_characters_is_refused_on_create_and_update() {
        for alias in ["example.com:8080", "broker/a", "broker@a", "\"broker\""] {
            assert!(create_of(&with("contextSourceAlias", json!(alias))).is_err(), "{alias} on create");
            assert!(body_of(&json!({"contextSourceAlias": alias})).is_err(), "{alias} on update");
        }
    }

    #[test]
    fn a_context_source_alias_of_token_characters_is_created_and_updated_as_written() {
        for alias in ["broker-a", "broker.example.org", "a_b~c!#$%&'*+^`|", "broker-a~fleet"] {
            let created = create_of(&with("contextSourceAlias", json!(alias))).expect("a token alias");
            pretty_assertions::assert_eq!(created.context_source_alias.as_ref().map(ContextSourcePseudonym::as_str), Some(alias));
            let fragment = body_of(&json!({"contextSourceAlias": alias}))
                .expect("a body")
                .into_update_fragment()
                .expect("a token alias");
            pretty_assertions::assert_eq!(fragment.context_source_alias.as_set().map(ContextSourcePseudonym::as_str), Some(alias));
        }
    }

    /// `endpoint` is the root of the source's NGSI-LD API, which clause 6.2
    /// gives the scheme `http` or `https`, so an endpoint of any other scheme
    /// is refused as the body is read, on create and on update.
    #[test]
    fn an_endpoint_that_is_no_http_or_https_uri_is_refused_on_create_and_update() {
        for endpoint in ["ftp://x/y", "file:///etc/passwd"] {
            let created = create_of(&with("endpoint", json!(endpoint))).expect_err("no NGSI-LD API root on create");
            assert!(created.contains("endpoint must be an absolute http or https URI"), "{endpoint}: {created}");
            let updated = body_of(&json!({"endpoint": endpoint})).expect_err("no NGSI-LD API root on update");
            assert!(
                updated.to_string().contains("endpoint must be an absolute http or https URI"),
                "{endpoint}: {updated}"
            );
        }
    }

    #[test]
    fn an_http_or_https_endpoint_is_created_and_updated_as_written() {
        for endpoint in ["http://source.example.org:1026", "https://source.example.org/broker1"] {
            let created = create_of(&with("endpoint", json!(endpoint))).expect("an NGSI-LD API root");
            pretty_assertions::assert_eq!(created.endpoint.as_str(), endpoint);
            let fragment = body_of(&json!({"endpoint": endpoint}))
                .expect("a body")
                .into_update_fragment()
                .expect("an NGSI-LD API root");
            pretty_assertions::assert_eq!(fragment.endpoint.as_ref().map(DereferenceableUri::as_str), Some(endpoint));
        }
    }

    /// Clause 5.5.8 lets an update delete optional members only: the members of
    /// cardinality 1 and the forwarding mode stay.
    #[test]
    fn update_refuses_to_delete_type_information_endpoint_or_mode() {
        for (member, spelling) in [
            ("type", json!("urn:ngsi-ld:null")),
            ("information", json!("urn:ngsi-ld:null")),
            ("information", json!(["urn:ngsi-ld:null"])),
            ("endpoint", json!("urn:ngsi-ld:null")),
            ("mode", json!("urn:ngsi-ld:null")),
        ] {
            let refused = body_of(&json!({ member: spelling }))
                .map_err(|error| error.to_string())
                .and_then(|body| body.into_update_fragment().map_err(|error| error.to_string()));
            assert!(refused.is_err(), "{member} = {spelling} must be rejected");
        }
    }

    /// Clause 6.3.2: read within a position limit, each geometry member past
    /// it, written as an object or as the clause 4.7.2 string bare or as a
    /// value object, is recorded no further than the limit, and its admission
    /// refuses it as too large naming the member; at the limit it reads as
    /// without one.
    #[test]
    fn a_registration_geometry_past_the_limit_its_body_is_read_within_is_refused_as_too_large() {
        let bounds = |positions: usize| {
            DecodeBounds::new(
                GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit")),
                JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")),
            )
        };
        let admitted = GeometryCensusLimits {
            positions: GeometryPositionLimit::new(NonZeroUsize::new(10).expect("a positive limit")),
            values: JsonValueLimit::new(NonZeroUsize::new(100).expect("a positive limit")),
        };
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]});
        let spellings = [line.clone(), json!(line.to_string()), json!({"@value": line.to_string()})];
        for (member, spelled) in [CsrMember::Location, CsrMember::ObservationSpace, CsrMember::OperationSpace]
            .into_iter()
            .flat_map(|member| spellings.iter().map(move |spelled| (member, spelled)))
        {
            let text = json!({ member.key(): spelled }).to_string();
            let past = read_within_bounds::<RegistrationBody>(text.as_bytes(), ContextReading::keyword_spellings(), bounds(2)).expect("the body reads");
            let refused = admit_registration_geometries(past.geometries(), admitted).expect_err("a geometry past the limit");
            assert!(
                matches!(
                    refused,
                    RegistrationError::GeometryTooLarge { member: refused_member, over: GeometryOverLimit::Positions { limit } }
                        if refused_member == member && limit.get() == 2
                ),
                "{refused:?}: {spelled}"
            );
            let within = read_within_bounds::<RegistrationBody>(text.as_bytes(), ContextReading::keyword_spellings(), bounds(3)).expect("the body reads");
            let whole = RegistrationBody::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the body reads");
            pretty_assertions::assert_eq!(within.geometries().collect::<Vec<_>>(), whole.geometries().collect::<Vec<_>>());
            assert!(admit_registration_geometries(within.geometries(), admitted).is_ok());
        }
    }
}
