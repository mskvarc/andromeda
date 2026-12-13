//! A request body admitted from its text, held until the user `@context` it
//! was submitted with is admitted, and decoded under that context.
//!
//! Clause 5.5.4 judges a payload "syntactically correct, according to the
//! @context", so the context is resolved before anything is judged under it:
//! a context that cannot be retrieved is clause 5.5.6's
//! `LdContextNotAvailable`, and clause 5.5.7 refuses a scoped or an embedded
//! user `@context` before the payload's own rules are applied. The payload is
//! read under that context too: a member written `@id` or `@type` (clause
//! 4.4), or under a term the context defines for a core term (clause 5.5.7),
//! is the core term it stands for. The extractor therefore only admits the
//! text, and the body is decoded once, when its [`AdmittedContext`] is handed
//! over, on the blocking pool when it is large.
//!
//! A context with a term that redefines a core term has every member written
//! under such a term read by the JSON-LD processor before a body that reads
//! such members in the core member's place is decoded: such a member means
//! what the processor expands it to, which the decoding cannot ask for. A body
//! that holds such members as written (an entity, which the processor expands
//! whole once the typed walk declines it) is decoded with no reading: reading
//! its members first would expand every value of them before the entity is
//! held to its value limit (clause 6.3.2), and the decoding would drop what it
//! read. The members are found in one pass over the text and read
//! in rounds bounded by how deep they nest, never by how many there are, and
//! the body is decoded once with those readings. The members read hold at
//! most the request's entity value limit of values together, each counted
//! from its text before the processor is handed it, as the processor's
//! expansion of a value costs many times its text. A body large enough to leave
//! the executor by its length alone has its members found, read and decoded on
//! the blocking pool together, under one permit. A smaller body has its
//! members found on the calling task, where its decoding alone would run, and
//! once it holds any, the reading and the decoding are weighed by the work
//! they are bounded by ([`HELD_MEMBER_WORK_LENGTHS`] body lengths), so a body
//! whose reading costs what a large decode does leaves the executor too. A
//! body holding none is decoded where its length decides. The first member
//! the decoding meets that the processor read as no value of its core member
//! refuses the body with `BadRequestData` naming that member, and one left
//! unread past the value limit with `RequestEntityTooLarge` (clause 6.3.2).
//! A body read under any other context is read with no reading.

use crate::{
    admitted_payload::AdmittedPayload,
    blocking_decode::{BlockingDecodePolicy, DecodeSite, decode_payload, decode_site, read_payload},
    request_decode_bounds::RequestDecodeBounds,
    undecodable_body::{DecodeReason, UndecodableBody},
};
use andromeda_failure_classification::{classified_report::ClassifiedReport, internal_failure_summary::InternalFailureSummary};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::{redefined_member_expansion::RedefinedMemberExpansion, user_context_admission::AdmittedContext};
use andromeda_ngsi_ld_expansion::{
    held_member_readings::{HeldMemberReadings, READ_BODY_LENGTHS},
    held_member_refusal::HeldMemberRefusal,
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    attribute::{member_reading::MemberReading, written_attribute::WrittenAttribute},
    request_body::HeldMembers,
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_representation::{
    compact_node::context_reading::ContextReading,
    context_terms::ContextTerms,
    held_member::HeldMember,
    held_member_scan::held_members,
    redefining_term::RedefiningTerm,
};
use axum::http::Uri;
use derive_where::derive_where;
use std::sync::Arc;
use thiserror::Error;

/// How many times the length of a body holding members under terms
/// redefining core terms the reading of those members and the decoding of the
/// body weigh against the size from which decoding leaves the executor: the
/// body decoded once, and at most [`READ_BODY_LENGTHS`] body lengths of values
/// read by the processor, each expanded under its term and under the core
/// term.
pub(crate) const HELD_MEMBER_WORK_LENGTHS: usize = 1 + 2 * READ_BODY_LENGTHS;

/// How a body is read from its admitted text under the terms of its context,
/// for the request it names.
type BodyReading<T> = Arc<dyn Fn(&AdmittedPayload, ContextReading<'_>, &Uri) -> Result<T, ProblemResponse> + Send + Sync>;

/// A member under a term redefining a core term that a decoding met with no
/// reading and no refusal, though every member it can meet is read before it.
#[derive(Debug, Error)]
#[error("the decoding met the member {member}, which no reading before it found")]
struct UnfoundHeldMember {
    /// The term the member was written under.
    member: RedefiningTerm,
}

/// A request body admitted as text, read as a `T` once its context is.
///
/// A copy shares the text and the reading, so a creating request can be
/// judged once before its tenant is provisioned and read again after.
#[must_use = "a submitted body is read once its context is admitted"]
#[derive_where(Clone)]
pub struct SubmittedBody<T> {
    /// The admitted text of the body.
    text: AdmittedPayload,
    /// The request URI, the `instance` of every refusal of the body.
    uri: Uri,
    /// How the body is decoded beside the executor, when the stack published
    /// it.
    blocking_decode: Option<BlockingDecodePolicy>,
    /// The bounds the request's payload is recorded within, when the stack
    /// published them: the members read before the body is decoded hold at
    /// most their entity value limit of values together.
    decode_bounds: Option<RequestDecodeBounds>,
    /// How the decoding takes a member under a term redefining a core term.
    held_members: HeldMembers,
    /// How the body is read from its text.
    read: BodyReading<T>,
}

impl<T: Send + 'static> SubmittedBody<T> {
    /// The body `text` of the request `uri`, read with `read` once its context
    /// is admitted, taking a member under a term redefining a core term as
    /// `held_members` says, within the request's `decode_bounds`.
    pub(crate) fn new(
        text: AdmittedPayload,
        uri: Uri,
        blocking_decode: Option<BlockingDecodePolicy>,
        decode_bounds: Option<RequestDecodeBounds>,
        held_members: HeldMembers,
        read: impl Fn(&AdmittedPayload, ContextReading<'_>, &Uri) -> Result<T, ProblemResponse> + Send + Sync + 'static,
    ) -> SubmittedBody<T> {
        SubmittedBody {
            text,
            uri,
            blocking_decode,
            decode_bounds,
            held_members,
            read: Arc::new(read),
        }
    }

    /// The body read under `context`, which the operation admitted first,
    /// every member under a term of the context redefining a core term read
    /// by the JSON-LD processor before it when the body reads such members
    /// in the core member's place.
    ///
    /// # Errors
    ///
    /// Returns the refusal the body's payload rules gave it, a
    /// `BadRequestData` naming a member written under a term redefining a core
    /// term whose expansion is no value of the core member, a
    /// `RequestEntityTooLarge` naming the entity value limit for such a member
    /// left unread past it, and an `InternalError` when the blocking decoding
    /// task fails.
    pub async fn admitted(self, context: &AdmittedContext) -> Result<T, ProblemResponse> {
        match (self.held_members, context.redefined_member_expansion()) {
            (HeldMembers::ReadByProcessor, Some(expansion)) => self.read_with_held_members(context.terms(), expansion).await,
            (HeldMembers::ReadByProcessor, None) | (HeldMembers::AsWritten, Some(_) | None) => self.decoded(Arc::clone(context.terms())).await,
        }
    }

    /// Decode the body through `terms`, on the blocking pool when it is
    /// large.
    async fn decoded(self, terms: Arc<ContextTerms>) -> Result<T, ProblemResponse> {
        let SubmittedBody {
            text,
            uri,
            blocking_decode,
            decode_bounds: _,
            held_members: _,
            read,
        } = self;
        let instance = uri.clone(); // clone: the closure moves the URI, so the failure path keeps its own copy
        decode_payload(blocking_decode.as_ref(), text.len(), move || read(&text, terms.reading(), &uri))
            .await
            .map_err(|failure| ProblemResponse::classified(failure.report(), instance))?
    }

    /// Read the body through `terms`, every member under a term redefining a
    /// core term read by the JSON-LD processor through `expansion` first, and
    /// decode it once with those readings: all of it on the blocking pool,
    /// under one permit, when the body is large, and otherwise the members
    /// found on the calling task and the rest placed by the work it weighs.
    async fn read_with_held_members(self, terms: &Arc<ContextTerms>, expansion: &RedefinedMemberExpansion) -> Result<T, ProblemResponse> {
        let SubmittedBody {
            text,
            uri,
            blocking_decode,
            decode_bounds,
            held_members: _,
            read,
        } = self;
        let instance = uri.clone(); // clone: the reading moves the URI, so the failure path keeps its own copy
        let bytes = text.len();
        let body = HeldMemberBody {
            text,
            uri,
            terms: Arc::clone(terms),
            expansion: expansion.clone(), // clone: the reading may move to the blocking pool, which takes what it reads by value
            values: decode_bounds.map(|bounds| bounds.bounds().entity_values()),
            read,
        };
        let policy = blocking_decode.as_ref();
        let outcome = match decode_site(policy, bytes) {
            DecodeSite::BlockingPool => read_payload(policy, bytes, move || body.read()).await,
            DecodeSite::CallingTask => {
                let found = body.found()?;
                read_payload(policy, body.work_bytes(&found), move || body.read_found(found)).await
            }
        };
        outcome.map_err(|failure| ProblemResponse::classified(failure.report(), instance))?
    }
}

/// A body read with its members written under a term redefining a core term,
/// owning what the reading needs wherever it runs.
struct HeldMemberBody<T> {
    /// The admitted text of the body.
    text: AdmittedPayload,
    /// The request URI, the `instance` of every refusal of the body.
    uri: Uri,
    /// The terms of the context the body is read under.
    terms: Arc<ContextTerms>,
    /// The processor the members are read by, under the same context.
    expansion: RedefinedMemberExpansion,
    /// The most JSON values the members read may hold together: the
    /// request's entity value limit, or `None` where the stack published no
    /// bounds and the members are bounded by their bytes alone.
    values: Option<JsonValueLimit>,
    /// How the body is read from its text.
    read: BodyReading<T>,
}

impl<T> HeldMemberBody<T> {
    /// The members of the text found, then read and the body decoded as
    /// [`HeldMemberBody::read_found`] does.
    async fn read(self) -> Result<T, ProblemResponse> {
        let found = self.found()?;
        self.read_found(found).await
    }

    /// The members of the text written under terms redefining core terms,
    /// outside the values of such members.
    fn found(&self) -> Result<Vec<HeldMember>, ProblemResponse> {
        held_members(self.text.bytes(), self.terms.reading().aliases()).map_err(|error| self.undecodable(error))
    }

    /// The length of a payload whose decode costs what reading `found` and
    /// decoding the body do: the body's own length when it holds no member.
    const fn work_bytes(&self, found: &[HeldMember]) -> usize {
        match found {
            [] => self.text.len(),
            [_, ..] => self.text.len().saturating_mul(HELD_MEMBER_WORK_LENGTHS),
        }
    }

    /// The members `found` in the text read by the processor, and the body
    /// decoded once with their readings; the first member the decoding met
    /// with no reading refuses it.
    async fn read_found(self, found: Vec<HeldMember>) -> Result<T, ProblemResponse> {
        let aliases = self.terms.reading().aliases();
        let (holding, mut refusals) = HeldMemberReadings::read(found, self.text.len(), self.values, aliases, &self.expansion)
            .await
            .map_err(|error| self.undecodable(error))?
            .into_parts();
        let decoded = (self.read)(&self.text, self.terms.reading().holding(&holding), &self.uri);
        match holding.into_unread() {
            None => decoded,
            Some(member) => Err(self.refused(&member, refusals.remove(&member))),
        }
    }

    /// The refusal of the body for `member`, which its decoding met with no
    /// reading: `refusal` as `RequestEntityTooLarge` for a member left unread
    /// past the value limit (clause 6.3.2), and as `BadRequestData` otherwise.
    fn refused(&self, member: &HeldMember, refusal: Option<HeldMemberRefusal>) -> ProblemResponse {
        let report = match refusal {
            Some(refusal @ HeldMemberRefusal::OverValues { .. }) => ClassifiedReport::public(NgsiLdErrorType::RequestEntityTooLarge, refusal.to_string()),
            Some(
                refusal @ (HeldMemberRefusal::Unexpandable { .. }
                | HeldMemberRefusal::Unshaped { .. }
                | HeldMemberRefusal::Unheld { .. }
                | HeldMemberRefusal::Unwritable { .. }
                | HeldMemberRefusal::OverRead { .. }),
            ) => ClassifiedReport::public(NgsiLdErrorType::BadRequestData, refusal.to_string()),
            None => ClassifiedReport::internal(
                &UnfoundHeldMember {
                    member: member.term().clone(), // clone: the failure outlives the borrowed member
                },
                InternalFailureSummary::REQUEST_DECODING,
            ),
        };
        ProblemResponse::classified(report, self.uri.clone()) // clone: the refusal owns its copy of the request URI
    }

    /// The `BadRequestData` of a body whose text, or a value of it, is no
    /// JSON value the reader reads.
    fn undecodable(&self, error: sonic_rs::Error) -> ProblemResponse {
        let refusal = UndecodableBody::Document {
            reason: DecodeReason::Refused(error),
        };
        ProblemResponse::classified(ClassifiedReport::public(NgsiLdErrorType::BadRequestData, refusal.to_string()), self.uri.clone()) // clone: the refusal owns its copy of the request URI
    }
}

impl SubmittedBody<WrittenAttribute> {
    /// The member the bare Attribute Fragment of clauses 5.6.4 and 5.6.19 is,
    /// read under `context` for the attribute name `attribute` the request
    /// path carries.
    ///
    /// # Errors
    ///
    /// Returns the refusal of [`SubmittedBody::admitted`], and a
    /// `BadRequestData` for a fragment no clause admits where an attribute
    /// stands (clause 5.5.4).
    pub async fn admitted_attribute<M: MemberReading>(self, attribute: &AttributeName, context: &AdmittedContext) -> Result<M, ProblemResponse> {
        let instance = self.uri.clone(); // clone: admitted consumes self, so the refusal keeps its own copy of the URI
        let written = self.admitted(context).await?;
        written
            .read(attribute, context.terms().reading())
            .map_err(|refused| ProblemResponse::classified(ClassifiedReport::public(NgsiLdErrorType::BadRequestData, refused.to_string()), instance))
    }
}

#[cfg(test)]
mod tests {
    use crate::{admitted_payload::AdmittedPayload, submitted_body::SubmittedBody};
    use andromeda_failure_classification::classified_report::ClassifiedReport;
    use andromeda_http_response::problem_response::ProblemResponse;
    use andromeda_json_literal::piece::JsonPiece;
    use andromeda_jsonld::user_context_admission::AdmittedContext;
    use andromeda_ngsi_ld_model::request_body::HeldMembers;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use axum::{body::Bytes, http::Uri};
    use std::{borrow::Cow, fmt::Debug, str};

    fn uri() -> Uri {
        Uri::from_static("/ngsi-ld/v1/entityMaps/urn:ngsi-ld:EntityMap:1")
    }

    /// The body `text`, admitted.
    fn admitted(text: &'static str) -> AdmittedPayload {
        AdmittedPayload::admit(Bytes::from_static(text.as_bytes())).expect("an admitted body")
    }

    /// A body read as the number it holds.
    fn decodable() -> SubmittedBody<u8> {
        SubmittedBody::new(admitted("7"), uri(), None, None, HeldMembers::ReadByProcessor, |text, _reading, _uri| {
            Ok(str::from_utf8(text.bytes()).ok().and_then(|digits| digits.parse().ok()).unwrap_or_default())
        })
    }

    fn refused() -> SubmittedBody<u8> {
        SubmittedBody::new(admitted("null"), uri(), None, None, HeldMembers::ReadByProcessor, |_text, _reading, uri| {
            Err(ProblemResponse::classified(
                ClassifiedReport::public(NgsiLdErrorType::BadRequestData, "undecodable"),
                uri.clone(),
            ))
        })
    }

    /// A body read as the core term the name it holds, a JSON string, stands
    /// for.
    fn spelled(name: &'static str) -> SubmittedBody<String> {
        SubmittedBody::new(admitted(name), uri(), None, None, HeldMembers::ReadByProcessor, |text, reading, _uri| {
            let name = text.piece().ok().and_then(JsonPiece::as_str).unwrap_or(Cow::Borrowed(""));
            Ok(reading.aliases().core_name(name).into_owned())
        })
    }

    /// The type and detail of a refusal.
    fn refusal(response: Result<impl Debug, ProblemResponse>) -> (NgsiLdErrorType, String) {
        let problem = response.expect_err("refused");
        (problem.problem().error_type(), problem.problem().detail().to_owned())
    }

    #[tokio::test]
    async fn an_admitted_body_is_its_decoded_value_or_its_refusal() {
        let context = AdmittedContext::core_only();
        pretty_assertions::assert_eq!(decodable().admitted(&context).await.ok(), Some(7));
        pretty_assertions::assert_eq!(
            refusal(refused().admitted(&context).await),
            (NgsiLdErrorType::BadRequestData, "undecodable".to_owned())
        );
    }

    /// Clause 4.4: the keyword spellings are read as the core terms under the
    /// Core `@context` alone.
    #[tokio::test]
    async fn a_body_is_read_through_the_aliases_of_its_context() {
        let context = AdmittedContext::core_only();
        pretty_assertions::assert_eq!(spelled(r#""@type""#).admitted(&context).await.ok().as_deref(), Some("type"));
        pretty_assertions::assert_eq!(spelled(r#""@id""#).admitted(&context).await.ok().as_deref(), Some("id"));
        pretty_assertions::assert_eq!(spelled(r#""speed""#).admitted(&context).await.ok().as_deref(), Some("speed"));
    }
}
