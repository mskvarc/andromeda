//! The temporal query as the client wrote it, compiled once and only when
//! something reads it.
//!
//! A walk over the request's URI is paged under the identity of the written
//! query (clause 5.5.9.1), and an Entity Map is fingerprinted by it (clause
//! 5.5.14), both before an Entity Map narrows its identifiers and before split
//! entities defer its filters. A query read by neither, a posted walk under no
//! map, is never compiled as written.

use crate::temporal::{ContextSpec, ProblemResponse, ResultInstanceExt, TemporalQueryParameters, query::request_entity_map::open_window};
use andromeda_ngsi_ld_query::{projection::attrs_selection::AttrsAdmission, temporal::compiled::CompiledTemporalQuery};
use andromeda_ngsi_ld_request::query::temporal::{admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use andromeda_temporal::{query_reading::QueryReading, service::TemporalService};
use axum::http::Uri;
use std::sync::OnceLock;

/// The query as the client wrote it, compiled under the broker's own language
/// targeting on first use.
pub(super) struct WrittenQuery<'a> {
    /// The service the query compiles in.
    service: &'a TemporalService,
    /// The `@context` the query's terms expand under.
    context: &'a ContextSpec,
    /// The parameters as the client wrote them, before an Entity Map narrows
    /// the request's own, admitted with an omitted window opened.
    admitted: AdmittedTemporalRequest,
    /// The request a failure is reported against.
    instance: &'a Uri,
    /// The compiled query, once something read it.
    compiled: OnceLock<CompiledTemporalQuery>,
}

impl<'a> WrittenQuery<'a> {
    /// The query `params` hold as the client wrote them.
    ///
    /// A follow-up under an Entity Map may omit the temporal window, which the
    /// identity does not carry, so an omitted one is stood for the open window
    /// the compilation needs.
    ///
    /// # Errors
    ///
    /// The classified failure of opening the window and of admitting the
    /// query.
    pub(super) fn new(
        service: &'a TemporalService,
        context: &'a ContextSpec,
        mut params: TemporalQueryParameters,
        instance: &'a Uri,
    ) -> Result<WrittenQuery<'a>, ProblemResponse> {
        open_window(&mut params).with_instance(instance)?;
        let admitted = params
            .admit(TemporalQueryOperation::Query, service.linked_retrieval(), service.filter_admission())
            .with_instance(instance)?;
        Ok(WrittenQuery {
            service,
            context,
            admitted,
            instance,
            compiled: OnceLock::new(),
        })
    }

    /// The `@context` the query's terms expand under.
    pub(super) const fn context(&self) -> &'a ContextSpec {
        self.context
    }

    /// The query admitted as the client wrote it, with an omitted window opened.
    pub(super) fn into_admitted(self) -> AdmittedTemporalRequest {
        self.admitted
    }

    /// The compiled query, compiled on the first call.
    ///
    /// # Errors
    ///
    /// The classified failure of compiling the query.
    pub(super) async fn compiled(&self) -> Result<&CompiledTemporalQuery, ProblemResponse> {
        if let Some(compiled) = self.compiled.get() {
            return Ok(compiled);
        }
        let compiled = self.compile().await?;
        Ok(self.compiled.get_or_init(|| compiled))
    }

    /// Compile the written parameters.
    async fn compile(&self) -> Result<CompiledTemporalQuery, ProblemResponse> {
        self.service
            .compile_temporal_query(
                &self.admitted,
                QueryReading {
                    context: self.context,
                    language_targeting: self.service.language_targeting(),
                },
                AttrsAdmission::ReifiedScopeAdmitted,
            )
            .await
            .with_instance(self.instance)
    }
}
