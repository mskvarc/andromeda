//! How a failed rendering is reported.
//!
//! A rendering fails in two ways a client can tell apart: a page of a
//! collection that passed the bytes one page may hold, which the client can
//! fix by asking for a smaller `limit` (clause 5.5.6 `TooManyResults`), and a
//! body the broker could not write, which is its own fault. Every binding that
//! renders reports both here, so a page is refused alike whichever collection
//! it belongs to.

use andromeda_failure_classification::{classified_report::ClassifiedReport, internal_failure_summary::InternalFailureSummary};
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_render::error::RenderError;

/// The report of `error`: `TooManyResults` naming where a page stopped, or
/// an internal failure summarised as `summary`.
#[must_use]
pub fn classify_render_error(error: &RenderError, summary: InternalFailureSummary) -> ClassifiedReport {
    match error {
        RenderError::PageTooLarge(refusal) => ClassifiedReport::public(NgsiLdErrorType::TooManyResults, refusal.to_string()),
        RenderError::Serialization { .. } | RenderError::Write { .. } | RenderError::TemporalGeoJson => ClassifiedReport::internal(error, summary),
    }
}

#[cfg(test)]
mod tests {
    use crate::render_failure::classify_render_error;
    use andromeda_failure_classification::internal_failure_summary::InternalFailureSummary;
    use andromeda_http_headers::media_type::ResponseMediaType;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use andromeda_ngsi_ld_render::{
        context::ResponseContext,
        error::{RenderError, RenderedShape},
        page_ceiling::PageByteCeiling,
        response::ResponseRenderer,
    };
    use axum::http::StatusCode;
    use serde::Serialize;

    /// An item serialised as `{"id":"…"}`.
    #[derive(Serialize)]
    struct Item {
        id: &'static str,
    }

    /// The refusal of a page of two items of 14 bytes each held to 20 bytes.
    fn refused_page() -> RenderError {
        ResponseRenderer::new(ResponseMediaType::Json, ResponseContext::Absent)
            .with_page(&[Item { id: "urn:a" }, Item { id: "urn:b" }], PageByteCeiling::new(20))
            .render_into(Vec::new())
            .expect_err("31 bytes do not fit 20")
    }

    #[test]
    fn a_page_too_large_is_too_many_results_with_its_message() {
        let refused = refused_page();
        let report = classify_render_error(&refused, InternalFailureSummary::RESPONSE_RENDERING);
        pretty_assertions::assert_eq!(report.error_type(), NgsiLdErrorType::TooManyResults);
        pretty_assertions::assert_eq!(report.classification().status_code(), StatusCode::FORBIDDEN);
        let RenderError::PageTooLarge(refusal) = &refused else {
            panic!("a page refusal: {refused:?}");
        };
        pretty_assertions::assert_eq!(report.detail(), refusal.to_string());
        assert!(
            report
                .detail()
                .contains("with 1 of its 2 members written, more than the 20 bytes one page may hold"),
            "{}",
            report.detail()
        );
    }

    #[test]
    fn a_serialisation_failure_stays_internal() {
        let source = sonic_rs::from_str::<u8>("not a number").expect_err("the input is not a u8");
        let failure = RenderError::serialization(RenderedShape::Entity, source);
        let report = classify_render_error(&failure, InternalFailureSummary::RESPONSE_RENDERING);
        pretty_assertions::assert_eq!(report.error_type(), NgsiLdErrorType::InternalError);
        pretty_assertions::assert_eq!(report.classification().status_code(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
