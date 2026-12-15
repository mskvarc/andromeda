//! Handlers for the `/csourceRegistrations` endpoints.

use crate::{
    error::{RegistrationCountError, RegistrationResultExt, internal_problem},
    state::RegistrationTenantState,
};
use andromeda_failure_classification::internal_failure_summary::InternalFailureSummary;
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::{
    accept::AcceptFormatNoGeo,
    api_root::ApiRoot,
    context::ContextUrl,
    jsonld::JsonLd,
    pagination_policy::RequestPagination,
    path_segment::RegistrationId,
    prefer::PreferHeader,
    protocol::NgsiLdProtocolHeaders,
    query::ValidatedQuery,
    response_context_request::ResponseContextRequest,
    tenant_state::ExistingTenantState,
    typed_path::TypedPath,
};
use andromeda_http_headers::via::Via;
use andromeda_http_response::{
    collection::NgsiLdCollectionResponse,
    pagination::{PageOutcome, append_page_links},
    problem_response::ProblemResponse,
    rendered_response::RenderedResponse,
    single::NgsiLdResponse,
};
use andromeda_jsonld::user_context_admission::admit_user_context;
use andromeda_ngsi_ld_query::count_policy::CountPolicy;
use andromeda_ngsi_ld_render::registration::RegistrationRenderer;
use andromeda_ngsi_ld_request::{
    empty::EmptyParams,
    pagination::{
        page_pointers::PagePointers,
        page_request::{CollectionOrder, PageRequest},
    },
    query::{QUERY_PAGE_SIZE, csr::CsrQueryParameters},
    registration_retrieval::RegistrationRetrieveParams,
};
use andromeda_registration::{query::DiscoveredRegistrations, registration_body::RegistrationBody};
use axum::{
    extract::OriginalUri,
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// Retrieve Context Source Registration (clause 5.10.1), rendered with the
/// request's `options`.
pub(crate) async fn get(
    ExistingTenantState(state): RegistrationTenantState,
    OriginalUri(uri): OriginalUri,
    api_root: ApiRoot,
    accept: AcceptFormatNoGeo,
    ContextUrl(context): ContextUrl,
    TypedPath(RegistrationId(registration_id)): TypedPath<RegistrationId>,
    ValidatedQuery(params): ValidatedQuery<RegistrationRetrieveParams>,
) -> Result<Response, ProblemResponse> {
    let registration = state.registrations.get(&registration_id, &context).await.with_registration_instance(&uri)?;
    let rendered = RegistrationRenderer::new(&registration)
        .with_sys_attrs(params.parse_options().with_registration_instance(&uri)?.sys_attrs)
        .render()
        .with_registration_instance(&uri)?;
    let ready = ResponseContextSource::new(state.registrations.engine(), &context, &state.context_hosting, &api_root)
        .start_rendering_normalized(accept.media_type(), PreferHeader::default().rendering_preferences())
        .await
        .with_registration_instance(&uri)?
        .with_body(&rendered);
    let response = RenderedResponse::resource(ready).with_registration_instance(&uri)?;
    Ok(NgsiLdResponse::ok(response).into_response())
}

/// Query Context Source Registrations (clause 5.10.2), one page per request.
pub(crate) async fn query(
    ExistingTenantState(state): RegistrationTenantState,
    OriginalUri(uri): OriginalUri,
    // Clause 6.3.4: `application/geo+json` is acceptable only on Retrieve Entity
    // and Query Entities; every other operation answers 406. Query Context
    // Source Registrations is clause 5.10.2, and clause 5.10.2.5 gives its
    // output as a JSON-LD array of registrations, which has no GeoJSON form.
    accept: AcceptFormatNoGeo,
    ResponseContextRequest { context, api_root, ceiling }: ResponseContextRequest,
    protocol: NgsiLdProtocolHeaders,
    RequestPagination {
        policy: pagination,
        context: page_context,
        query: page_query,
        pointed,
    }: RequestPagination,
    ValidatedQuery(params): ValidatedQuery<CsrQueryParameters>,
) -> Result<Response, ProblemResponse> {
    let options = params.parse_options().with_registration_instance(&uri)?;
    // The registrations are paged in identifier order in either pagination
    // mode.
    let window = pagination
        .window(
            &params.page,
            PageRequest {
                size: QUERY_PAGE_SIZE,
                order: CollectionOrder::Identifier,
                count: params.count,
                pointers: PagePointers::OverRequestUri,
                context: &page_context,
                query: &page_query,
            },
        )
        .with_registration_instance(&uri)?;
    // Clause 4.3.6.4: the `Via` chain lists the context sources the request
    // already passed through; clause 5.12 excludes their registrations.
    let encountered_sources: Vec<_> = protocol.incoming_via.iter().flat_map(Via::pseudonyms).cloned().collect(); // clone: the listing is owned across the store await, not borrowed from the Via chain.
    let DiscoveredRegistrations {
        registrations,
        total,
        boundary,
        reach,
    } = state
        .registrations
        .query(&params, &window, &encountered_sources, &context)
        .await
        .with_registration_instance(&uri)?;
    let registrations = registrations
        .iter()
        .map(|registration| RegistrationRenderer::new(registration).with_sys_attrs(options.sys_attrs).render())
        .collect::<Result<Vec<_>, _>>()
        .with_registration_instance(&uri)?;
    let ready = ResponseContextSource::new(state.registrations.engine(), &context, &state.context_hosting, &api_root)
        .start_rendering_normalized(accept.media_type(), PreferHeader::default().rendering_preferences())
        .await
        .with_registration_instance(&uri)?
        .with_page(&registrations, ceiling);
    let rendered = RenderedResponse::resource(ready).with_registration_instance(&uri)?;
    let pagination_total = i64::try_from(total).map_err(|error| {
        internal_problem(
            RegistrationCountError::OffsetPagination(error),
            InternalFailureSummary::new("internal registration error"),
            &uri,
        )
    })?;
    let mut response = NgsiLdCollectionResponse::ok(rendered);
    match params.count {
        CountPolicy::Emit => {
            let total_count = usize::try_from(total).map_err(|error| {
                internal_problem(
                    RegistrationCountError::ResponsePlatform(error),
                    InternalFailureSummary::new("internal registration error"),
                    &uri,
                )
            })?;
            response = response.with_total_count(total_count);
        }
        CountPolicy::Omit => {}
    }
    let mut response = response.into_response();
    // Clause 5.5.9.1: the cursor pointers and whether the collection continues are read
    // from the raw store page, before the clause-5.10.2.5 trim thinned it, so a
    // walk continues past every registration the store scanned.
    append_page_links(
        &mut response,
        &pointed,
        &page_context,
        &window,
        PageOutcome {
            total: Some(pagination_total),
            reach,
            boundary,
        },
        accept.media_type(),
    );
    Ok(response)
}

/// Update Context Source Registration (clause 5.9.3); answers 204.
pub(crate) async fn update(
    // Clause 6.3.20: the operation defines no parameter, so any is an
    // `InvalidRequest`; it is read first, before the tenant is resolved.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    ExistingTenantState(state): RegistrationTenantState,
    OriginalUri(uri): OriginalUri,
    TypedPath(RegistrationId(registration_id)): TypedPath<RegistrationId>,
    JsonLd { body, context }: JsonLd<RegistrationBody>,
) -> Result<Response, ProblemResponse> {
    let context = admit_user_context(state.registrations.engine(), context)
        .await
        .with_registration_instance(&uri)?;
    let body = body.admitted(&context).await?;
    state
        .registrations
        .update(&registration_id, body, &context)
        .await
        .with_registration_instance(&uri)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Delete Context Source Registration (clause 5.9.4); answers 204.
pub(crate) async fn delete(
    // Clause 6.3.20: the operation defines no parameter, so any is an
    // `InvalidRequest`; it is read first, before the tenant is resolved.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    ExistingTenantState(state): RegistrationTenantState,
    OriginalUri(uri): OriginalUri,
    TypedPath(RegistrationId(registration_id)): TypedPath<RegistrationId>,
) -> Result<Response, ProblemResponse> {
    state.registrations.delete(&registration_id).await.with_registration_instance(&uri)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use andromeda_http_extraction::{
        admitted_payload::AdmittedPayload,
        jsonld::JsonLd,
        request_decode_bounds::{ReadRefusal, RequestDecodeBounds, read_within},
        undecodable_body::UndecodableBody,
    };
    use andromeda_http_response::extraction_rejection::ExtractorRejection;
    use andromeda_jsonld::{
        engine::processor::JsonLdEngine,
        user_context_admission::{AdmittedContext, admit_user_context},
    };
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_lexicon::uri::UriParseError;
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use andromeda_registration::registration_body::RegistrationBody;
    use axum::{
        body::{Body, Bytes},
        extract::FromRequest,
        http::{
            Request,
            header::{CONTENT_LENGTH, CONTENT_TYPE},
        },
    };
    use std::num::NonZeroUsize;

    /// The result of reading `body` as the body of a Create Context Source
    /// Registration request, once the request context was admitted.
    async fn read(body: impl Into<String>) -> Result<RegistrationBody, String> {
        let body = body.into();
        let request = Request::builder()
            .uri("/ngsi-ld/v1/csourceRegistrations")
            .header(CONTENT_TYPE, "application/json")
            .header(CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .expect("the request builds");
        let JsonLd { body, .. } = JsonLd::<RegistrationBody>::from_request(request, &())
            .await
            .map_err(|rejection: ExtractorRejection| format!("{rejection:?}"))?;
        body.admitted(&AdmittedContext::core_only()).await.map_err(|problem| {
            assert_eq!(problem.problem().error_type(), NgsiLdErrorType::BadRequestData);
            problem.problem().detail().to_owned()
        })
    }

    /// The refusal `body`, sent as `content_type` as the body of a Create
    /// Context Source Registration request, fails to decode with once the
    /// context it names was admitted, and the detail of the `BadRequestData`
    /// it is answered with.
    async fn refused_under_its_context(content_type: &str, body: String) -> (UndecodableBody, String) {
        let request = Request::builder()
            .uri("/ngsi-ld/v1/csourceRegistrations")
            .header(CONTENT_TYPE, content_type)
            .header(CONTENT_LENGTH, body.len())
            .body(Body::from(body.clone()))
            .expect("the request builds");
        let JsonLd { body: held, context } = JsonLd::<RegistrationBody>::from_request(request, &())
            .await
            .unwrap_or_else(|rejection: ExtractorRejection| panic!("the request is extracted: {rejection:?}"));
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
        let admitted = admit_user_context(&engine, context).await.expect("the context is admitted");
        let reading = admitted.terms().reading();
        let payload = AdmittedPayload::admit(Bytes::from(body.clone())).expect("an admitted body");
        let Err(ReadRefusal::Undecodable(refusal)) = read_within::<RegistrationBody>(None, &payload, reading) else {
            panic!("the registration was decoded");
        };
        let Err(problem) = held.admitted(&admitted).await else {
            panic!("the registration was read");
        };
        pretty_assertions::assert_eq!(problem.problem().error_type(), NgsiLdErrorType::BadRequestData);
        (refusal, problem.problem().detail().to_owned())
    }

    /// A registration geometry refused while the body is read within the
    /// position limit is named by its member, as it is read without the limit:
    /// the reading's answer to the geometry asking for the limit is no member
    /// of the body.
    #[test]
    fn a_refused_geometry_read_within_the_position_limit_is_named_by_its_member() {
        let body = r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"entities": [{"type": "Vehicle"}]}], "location": {"type": "Pointy", "coordinates": [1, 2]}}"#;
        let bounds = RequestDecodeBounds::new(
            GeometryPositionLimit::new(NonZeroUsize::new(10).expect("a positive limit")),
            JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")),
        );
        for decode_bounds in [None, Some(bounds)] {
            let reading = ContextReading::keyword_spellings();
            let payload = AdmittedPayload::admit(Bytes::from(body.to_owned())).expect("an admitted body");
            let Err(ReadRefusal::Undecodable(refusal)) = read_within::<RegistrationBody>(decode_bounds, &payload, reading) else {
                panic!("the registration was decoded");
            };
            assert!(
                matches!(&refusal, UndecodableBody::Member { member, .. } if member.to_string() == "location"),
                "{decode_bounds:?}: {refusal}"
            );
        }
    }

    /// Table 5.2.8-1: the `id` of an `EntityInfo` is a URI, so a registration whose
    /// `information` names one written as a relative reference is
    /// `BadRequestData`, refused alike with and without a `@base`.
    #[tokio::test]
    async fn a_relative_entity_info_id_is_refused_alike_with_and_without_a_base() {
        let members = r#""type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"entities": [{"id": "e1", "type": "Vehicle"}]}]"#;
        let context = r#""@context": [{"@base": "http://example.org/things/"}, "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#;
        for (content_type, body) in [
            ("application/json", format!("{{{members}}}")),
            ("application/ld+json", format!("{{{context}, {members}}}")),
        ] {
            let (refusal, detail) = refused_under_its_context(content_type, body).await;
            let UndecodableBody::Member { member, reason } = &refusal else {
                panic!("{content_type}: the refusal names no member: {refusal}");
            };
            pretty_assertions::assert_eq!(member.to_string(), "information[0].entities[0].id", "{content_type}");
            pretty_assertions::assert_eq!(reason.to_string(), UriParseError.to_string(), "{content_type}");
            pretty_assertions::assert_eq!(detail, refusal.to_string(), "{content_type}");
        }
    }

    /// Clause 5.9.2: a registration with a geometry location and a member the
    /// specification does not define is read from the request text.
    #[tokio::test]
    async fn a_registration_is_read_into_its_typed_body_from_the_request_text() {
        let read = read(
            r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "location": {"type": "Point", "coordinates": [13.4, 52.5]}, "tier": 3}"#,
        )
        .await;
        assert!(read.is_ok(), "{read:?}");
    }

    /// Table 5.2.9-1 types a registration `location` as a `GeoJSON` geometry,
    /// so the `GeoProperty` an entity holds it as is no registration member.
    #[tokio::test]
    async fn a_registration_location_written_as_a_geo_property_is_bad_request_data() {
        let detail = read(r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}}}"#)
            .await
            .expect_err("a GeoProperty is no geometry");
        assert!(detail.contains("location"), "{detail}");
    }

    /// Clause 5.5.4: a member outside Table 5.2.9-1 is `BadRequestData`, and
    /// the refusal names the member it found it in.
    #[tokio::test]
    async fn a_member_outside_its_restriction_is_bad_request_data_naming_the_member() {
        let detail = read(r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "management": {"timeout": 0}}"#)
            .await
            .expect_err("a zero timeout is refused");
        assert!(detail.contains("management"), "{detail}");

        let detail = read(r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "location": {"type": "Point", "coordinates": [0.0, 91.0]}}"#)
            .await
            .expect_err("a latitude past the pole is refused");
        assert!(detail.contains("location"), "{detail}");
    }

    /// Clauses 4.4 and 5.5.4: a registration geometry holding a JSON-LD
    /// keyword other than `@type` and `@id` is `BadRequestData`, the detail
    /// naming the member and the keyword. An object holding `@value` is a
    /// value object (JSON-LD 1.1 section 9.5), refused as one naming the
    /// member it holds beside it.
    #[tokio::test]
    async fn a_registration_geometry_holding_another_json_ld_keyword_is_bad_request_data_naming_it() {
        let detail = read(r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "location": {"type": "Point", "coordinates": [1.5, 2.5], "@index": "depot"}}"#)
            .await
            .expect_err("a geometry holding @index is refused");
        assert_eq!(
            detail,
            "the request body member 'location' does not decode: the geometry holds the JSON-LD keyword '@index'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'"
        );
        let detail = read(r#"{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{"propertyNames": ["speed"]}], "location": {"type": "Point", "coordinates": [1.5, 2.5], "@value": 1}}"#)
            .await
            .expect_err("a value object holding a geometry's members is refused");
        assert_eq!(
            detail,
            "the request body member 'location' does not decode: the value object holds the member 'type', which a value object holding a string does not"
        );
    }

    /// Clause 4.7.2: a registration geometry written as the JSON string
    /// encoding it is admitted, and one encoding no geometry clause 4.7.1
    /// admits is `BadRequestData` naming the member.
    #[tokio::test]
    async fn a_registration_geometry_written_as_a_json_string_is_read_as_the_geometry_it_encodes() {
        let encoded = r#""{\"type\": \"Point\", \"coordinates\": [1.5, 2.5]}""#;
        let body = format!(
            r#"{{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{{"propertyNames": ["speed"]}}], "location": {encoded}, "observationSpace": {{"@value": {encoded}}}, "operationSpace": {encoded}}}"#
        );
        assert!(read(body.as_str()).await.is_ok(), "{body}");
        let refused = r#""{\"type\": \"Point\", \"coordinates\": [0.0, 91.0]}""#;
        let detail = read(&format!(
            r#"{{"type": "ContextSourceRegistration", "endpoint": "https://source.example.org", "information": [{{"propertyNames": ["speed"]}}], "observationSpace": {refused}}}"#
        ))
        .await
        .expect_err("a latitude past the pole is refused");
        assert!(detail.contains("observationSpace"), "{detail}");
    }
}
