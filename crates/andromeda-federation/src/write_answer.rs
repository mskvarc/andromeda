//! Reading what a context source answered a forwarded write with (clauses
//! 4.3.6.6, 5.2.18, 6.3.6 and 6.3.17).
//!
//! The status is the source's verdict on the operation. The body, when there
//! is one, is kept as the text the source wrote: a 207 `UpdateResult`, a batch
//! result, a problem detail or a created resource, each read typed by the one
//! that needs it. A source writes the attribute names of an `UpdateResult` in
//! the context the forwarded request named, while clause 6.3.6 has a 207 body
//! carry Fully Qualified Names, "as there is no context present"; so the
//! `UpdateResult` of a single-entity write is read once, its names expanded
//! against that forwarding context, before the answer is merged with the
//! broker's own. The `BatchOperationResult` of a purge names entities alone, so
//! it is read under no context.

use crate::{
    answer_body::AnswerBody,
    error::FederationError,
    federation_invariant::FederationInvariant,
    operation_answers::hold_on,
    outcome::{ForwardedWriteOutcome, TransportFailure},
    source_exchange::SentResponse,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{processor::JsonLdEngine, term_lookup::PreparedTermContext},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::update_result::UpdateResult;
use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, json_text::json_text};
use andromeda_ngsi_ld_problem_details::{
    batch_operation::{BatchEntityError, BatchErrorKind, BatchOperationResult},
    error_type::NgsiLdErrorType,
    problem_detail::ProblemClassification,
};
use andromeda_outbound_http::response_body::ResponseBody;
use serde::de::IgnoredAny;
use std::{str::FromStr, sync::Arc};
use tracing::warn;

/// The status of a partial success (clause 6.3.2).
const MULTI_STATUS: u16 = 207;

/// Read the body a source sent: absent when empty, refused to operators when
/// it is no JSON.
fn answer_body(registration: &Identifier, status: u16, body: ResponseBody) -> AnswerBody {
    if body.is_empty() {
        return AnswerBody::Absent;
    }
    match json_text(&body).and_then(sonic_rs::from_str::<IgnoredAny>) {
        Ok(IgnoredAny) => AnswerBody::Text(body),
        Err(error) => {
            warn!(registration = %registration, status, error = %JsonErrorText::new(&error), "context source answered a forwarded write with a body that is not JSON");
            AnswerBody::Absent
        }
    }
}

impl ForwardedWriteOutcome {
    /// Classify what `registration`'s context source answered a forwarded
    /// write with (clause 6.3.17).
    ///
    /// The status is the source's verdict on the operation whatever its body
    /// holds: a body that is not JSON cannot carry the clause 5.2.18
    /// `UpdateResult` or the problem detail it would add, so the outcome stands
    /// on its status alone, and the unreadable body is reported to operators
    /// with its typed parse failure. A body that was not read is reported the
    /// same way, but for a 207: it says that part of the operation failed and
    /// leaves it to the body which.
    pub(crate) fn of_sent(registration: &Identifier, sent: SentResponse) -> ForwardedWriteOutcome {
        let status = sent.status.as_u16();
        let body = match sent.body {
            Ok(body) => answer_body(registration, status, body),
            Err(refusal) => {
                warn!(%registration, status, %refusal, "a context source's answer to a forwarded write was not read");
                if status == MULTI_STATUS {
                    return ForwardedWriteOutcome::Transport(TransportFailure::AnswerRefused(refusal));
                }
                AnswerBody::Absent
            }
        };
        if sent.status.is_success() {
            ForwardedWriteOutcome::Completed { status, body }
        } else {
            ForwardedWriteOutcome::RemoteHttpFailure { status, body }
        }
    }
}

/// The outcome of a forwarded single-entity write with its 207 `UpdateResult`
/// read, its attribute names expanded from `forwarding`, the context the
/// request was written in, into Fully Qualified Names.
///
/// A body that is no `UpdateResult`, or a name that does not expand, leaves
/// the answer unreadable in Fully Qualified Names, which is reported as
/// [`TransportFailure::Unreadable`].
pub(crate) async fn with_full_update_result_names(engine: &JsonLdEngine, forwarding: &ContextSpec, outcome: ForwardedWriteOutcome) -> ForwardedWriteOutcome {
    let ForwardedWriteOutcome::Completed {
        status: MULTI_STATUS,
        body: AnswerBody::Text(text),
    } = outcome
    else {
        return outcome;
    };
    let prepared = engine.prepare_term_context(forwarding);
    let read = match json_text(&text).and_then(sonic_rs::from_str::<UpdateResult>) {
        Ok(result) => {
            hold_on([text.hold()]);
            full_update_result_names(engine, &prepared, result).await
        }
        Err(error) => Err(FederationError::MultiStatusUnreadable(error)),
    };
    match read {
        Ok(result) => ForwardedWriteOutcome::Completed {
            status: MULTI_STATUS,
            body: AnswerBody::UpdateResult(result),
        },
        Err(error) => ForwardedWriteOutcome::Transport(TransportFailure::Unreadable(Arc::new(error))),
    }
}

/// The outcome of a forwarded purge with its 207 `BatchOperationResult` read.
///
/// A 207 says that something of the purge failed and leaves it to the body what. One
/// without a body that reads as a result is reported as [`TransportFailure::Unreadable`],
/// since a purge taken for complete would hide what is left at the source. An error that
/// leaves nothing there is dropped from it ([`leaves_something`]).
pub(crate) fn with_batch_result(outcome: ForwardedWriteOutcome) -> ForwardedWriteOutcome {
    let ForwardedWriteOutcome::Completed { status: MULTI_STATUS, body } = outcome else {
        return outcome;
    };
    let text: &[u8] = match &body {
        AnswerBody::Text(text) => text,
        AnswerBody::Absent | AnswerBody::UpdateResult(_) | AnswerBody::BatchResult(_) | AnswerBody::Problem(_) => b"",
    };
    match json_text(text).and_then(sonic_rs::from_str::<BatchOperationResult>) {
        Ok(mut result) => {
            if let AnswerBody::Text(text) = &body {
                hold_on([text.hold()]);
            }
            result.errors.retain(leaves_something);
            ForwardedWriteOutcome::Completed {
                status: MULTI_STATUS,
                body: AnswerBody::BatchResult(result),
            }
        }
        Err(error) => ForwardedWriteOutcome::Transport(TransportFailure::Unreadable(Arc::new(FederationError::BatchResultUnreadable(error)))),
    }
}

/// Whether something of the purge is left after `error`, which its source reported.
///
/// An entity the source itself doesn't find is gone: another purge deleted it in between,
/// such as one of the same request under another registration. A registration that loops
/// leads back to a broker the request came through, which has purged what it holds before
/// it forwarded the request.
fn leaves_something(error: &BatchEntityError) -> bool {
    let BatchErrorKind::Known(classification) = &error.error.error_type else {
        return true;
    };
    let is_not_found = *classification == ProblemClassification::Category(NgsiLdErrorType::ResourceNotFound);
    *classification != ProblemClassification::LoopDetected && !(is_not_found && error.registration_id.is_none())
}

/// Expand the attribute names of a clause 5.2.18 `UpdateResult`.
async fn full_update_result_names(engine: &JsonLdEngine, forwarding: &PreparedTermContext, mut result: UpdateResult) -> Result<UpdateResult, FederationError> {
    for name in &mut result.updated {
        *name = expanded(engine, forwarding, name).await?;
    }
    for details in &mut result.not_updated {
        details.attribute_name = expanded(engine, forwarding, &details.attribute_name).await?;
    }
    Ok(result)
}

/// One attribute name, expanded against the forwarding context.
async fn expanded(engine: &JsonLdEngine, forwarding: &PreparedTermContext, name: &AttributeName) -> Result<AttributeName, FederationError> {
    let iri = engine.expand_term(name.as_str(), forwarding).await?;
    AttributeName::from_str(iri.as_str()).map_err(|error| FederationError::from(FederationInvariant::ForwardedName(error)))
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_body::AnswerBody,
        error::FederationError,
        outcome::{ForwardedWriteOutcome, TransportFailure},
        write_answer::{with_batch_result, with_full_update_result_names},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use bytes::Bytes;
    use sonic_rs::json;

    fn engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    /// The context the forwarded request was written in: the registration's
    /// `jsonldContext` spells the attribute `velocity`.
    fn forwarding() -> ContextSpec {
        ContextSpec::from_body(
            JsonLiteral::admit(&json!({"velocity": "https://example.org/speed", "brand": "https://example.org/brand"}).to_string())
                .expect("an admissible literal"),
        )
    }

    fn text(body: &sonic_rs::Value) -> AnswerBody {
        AnswerBody::Text(Bytes::from(body.to_string()).into())
    }

    /// Clause 6.3.6: a 207 body carries Fully Qualified Names, so the names a
    /// source wrote in the forwarding context are expanded before the answer is
    /// merged with the broker's own.
    #[tokio::test]
    async fn a_multi_status_update_result_is_read_back_in_full_names() {
        let outcome = ForwardedWriteOutcome::Completed {
            status: 207,
            body: text(&json!({
                "updated": ["brand"],
                "notUpdated": [{"attributeName": "velocity", "reason": "already exists"}]
            })),
        };

        let read = with_full_update_result_names(&engine(), &forwarding(), outcome).await;

        let ForwardedWriteOutcome::Completed {
            status: 207,
            body: AnswerBody::UpdateResult(result),
        } = read
        else {
            panic!("the update result is read: {read:?}");
        };
        pretty_assertions::assert_eq!(result.updated[0].as_str(), "https://example.org/brand");
        pretty_assertions::assert_eq!(result.not_updated[0].attribute_name.as_str(), "https://example.org/speed");
        pretty_assertions::assert_eq!(result.not_updated[0].reason, "already exists");
    }

    /// Any other outcome carries no `UpdateResult` and is left as it is.
    #[tokio::test]
    async fn an_outcome_without_an_update_result_is_left_alone() {
        let engine = engine();
        for outcome in [
            ForwardedWriteOutcome::Completed {
                status: 204,
                body: AnswerBody::Absent,
            },
            ForwardedWriteOutcome::RemoteHttpFailure {
                status: 400,
                body: text(&json!({"attributeName": "velocity"})),
            },
            ForwardedWriteOutcome::Completed {
                status: 207,
                body: AnswerBody::Absent,
            },
        ] {
            let read = with_full_update_result_names(&engine, &forwarding(), outcome.clone()).await;
            pretty_assertions::assert_eq!(format!("{read:?}"), format!("{outcome:?}"));
        }
        assert!(!matches!(
            with_full_update_result_names(
                &engine,
                &forwarding(),
                ForwardedWriteOutcome::Completed {
                    status: 204,
                    body: AnswerBody::Absent
                }
            )
            .await,
            ForwardedWriteOutcome::Transport(TransportFailure::Unreadable(_))
        ));
    }

    /// A 207 body that is no `UpdateResult` cannot be read in Fully Qualified
    /// Names.
    #[tokio::test]
    async fn a_multi_status_body_that_is_no_update_result_is_unreadable() {
        let outcome = ForwardedWriteOutcome::Completed {
            status: 207,
            body: text(&json!({"success": ["urn:ngsi-ld:Vehicle:1"], "errors": []})),
        };
        let read = with_full_update_result_names(&engine(), &forwarding(), outcome).await;
        let ForwardedWriteOutcome::Transport(TransportFailure::Unreadable(error)) = read else {
            panic!("the answer is unreadable: {read:?}");
        };
        assert!(matches!(error.as_ref(), FederationError::MultiStatusUnreadable(_)), "{error:?}");
        assert!(error.to_string().starts_with("the 207 body is not an UpdateResult: "), "{error}");
    }

    /// Clause 5.2.16: the 207 of a purge names the entities it succeeded and failed for.
    #[test]
    fn the_207_of_a_purge_is_read_as_a_batch_result() {
        let outcome = ForwardedWriteOutcome::Completed {
            status: 207,
            body: text(&json!({
                "success": ["urn:ngsi-ld:Vehicle:1"],
                "errors": [{"entityId": "urn:ngsi-ld:Vehicle:2", "error": {"type": "https://uri.etsi.org/ngsi-ld/errors/BadGateway", "title": "Bad gateway", "status": 502}}]
            })),
        };
        let ForwardedWriteOutcome::Completed {
            status: 207,
            body: AnswerBody::BatchResult(result),
        } = with_batch_result(outcome)
        else {
            panic!("the result is read");
        };
        pretty_assertions::assert_eq!(result.success[0].as_str(), "urn:ngsi-ld:Vehicle:1");
        pretty_assertions::assert_eq!(result.errors[0].entity_id.as_str(), "urn:ngsi-ld:Vehicle:2");
    }

    /// An entity the source doesn't find is gone, and a loop leads to a broker that has
    /// done its part. An entity that isn't found behind the source is another matter: the
    /// registration there may lead nowhere.
    #[test]
    fn the_errors_that_leave_nothing_at_a_source_are_dropped() {
        let error = |name: &str, status: u16, registration: Option<&str>| {
            let problem = json!({"type": format!("https://uri.etsi.org/ngsi-ld/errors/{name}"), "title": name, "status": status});
            json!({"entityId": "urn:ngsi-ld:Vehicle:1", "registrationId": registration, "error": problem})
        };
        for (reported, is_left) in [
            (error("ResourceNotFound", 404, None), false),
            (error("ResourceNotFound", 404, Some("urn:ngsi-ld:csr:1")), true),
            (error("LoopDetected", 508, Some("urn:ngsi-ld:csr:1")), false),
            (error("InternalError", 500, None), true),
        ] {
            let body = text(&json!({"success": [], "errors": [reported]}));
            let read = with_batch_result(ForwardedWriteOutcome::Completed { status: 207, body });
            let ForwardedWriteOutcome::Completed {
                body: AnswerBody::BatchResult(result),
                ..
            } = read
            else {
                panic!("the result is read: {read:?}");
            };
            pretty_assertions::assert_eq!(!result.errors.is_empty(), is_left, "{reported}");
        }
    }

    /// A 207 that doesn't say what failed counts as a failure, and any other answer
    /// stands on its status.
    #[test]
    fn the_207_of_a_purge_without_a_batch_result_is_unreadable() {
        for body in [AnswerBody::Absent, text(&json!({"updated": []})), text(&json!([]))] {
            let read = with_batch_result(ForwardedWriteOutcome::Completed { status: 207, body });
            let ForwardedWriteOutcome::Transport(TransportFailure::Unreadable(error)) = read else {
                panic!("the answer is unreadable: {read:?}");
            };
            assert!(matches!(error.as_ref(), FederationError::BatchResultUnreadable(_)), "{error:?}");
        }
        for status in [200, 204] {
            let body = AnswerBody::Absent;
            let read = with_batch_result(ForwardedWriteOutcome::Completed { status, body });
            assert!(matches!(read, ForwardedWriteOutcome::Completed { body: AnswerBody::Absent, .. }), "{read:?}");
        }
    }
}
