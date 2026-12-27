//! How much of the answers of context sources the broker reads and holds.
//!
//! One answer is held to what one request of a client is (clause 6.3.2): its
//! bytes, its JSON values, and the values each of its entities holds. All the
//! answers held at once are held to one budget of bytes, which the services of
//! every tenant share.
//!
//! What is made of an answer grows with its values more than with its bytes: a
//! number of one digit takes two bytes of text and many times that in the model.
//! So an answer takes room for its bytes, or for its values where they come to
//! more.

use crate::answer_refusal::AnswerRefusal;
use andromeda_configuration::schema::{
    federation::forwarding::{ForwardingConfig, ForwardingConfigError},
    request_limits::RequestLimitsConfig,
};
use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueCount, JsonValueLimit, ValueCensusError, count_values_within};
use andromeda_outbound_http::{
    response_body::{ArrivedBody, ResponseBody, ResponseBodyError, read_body},
    response_budget::{ResponseBudget, ResponseBudgetSpent},
};
use reqwest::Response;

/// The limits on what is read of context sources, shared by every tenant.
#[derive(Clone, Debug)]
pub struct AnswerLimits {
    /// The most bytes of one answer.
    largest: usize,
    /// The most JSON values one answer holds.
    values: JsonValueLimit,
    /// The most JSON values one entity of an answer holds.
    entity_values: JsonValueLimit,
    /// The bytes of answers held at once.
    budget: ResponseBudget,
}

/// The room a value takes at least, in bytes: about what one takes in the text of
/// an ordinary entity, whose member names, keywords and instants are most of it.
const VALUE_ROOM: usize = 16;

/// The most bytes read of an answer that carries no data.
pub(crate) const LARGEST_ACKNOWLEDGEMENT: usize = 1024 * 1024;

/// What an answer is asked for, which bounds how much of it is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnswerContent {
    /// Entities, their histories, what is discovered of them, or what a write came
    /// to for each of them.
    Data,
    /// That something was done, or a description of the source itself.
    Acknowledgement,
}

/// The body of an answer, or why it was not read.
pub(crate) type AnswerText = Result<ResponseBody, AnswerRefusal>;

impl AnswerLimits {
    /// The limits the broker is configured with, over a budget of which nothing is
    /// held yet.
    ///
    /// # Errors
    ///
    /// Returns [`ForwardingConfigError`] for a size past the platform's address
    /// width, which configuration loading refuses.
    pub fn configured(forwarding: &ForwardingConfig, requests: &RequestLimitsConfig) -> Result<AnswerLimits, ForwardingConfigError> {
        let largest = forwarding.max_answer_body_bytes()?;
        Ok(AnswerLimits {
            largest,
            values: JsonValueLimit::new(requests.max_json_values),
            entity_values: JsonValueLimit::new(requests.max_entity_json_values),
            budget: ResponseBudget::new(forwarding.max_answers_in_flight_bytes()?, largest),
        })
    }

    /// The most JSON values one entity a peer sends may hold, a history each
    /// instance.
    #[must_use]
    pub const fn entity_values(&self) -> JsonValueLimit {
        self.entity_values
    }

    /// Read the body of `response`, asked for `content`, held to these limits.
    ///
    /// # Errors
    ///
    /// Returns the failure of the connection, or of the time for the answer.
    pub(crate) async fn read(&self, response: Response, content: AnswerContent) -> Result<AnswerText, reqwest::Error> {
        let limit = match content {
            AnswerContent::Data => self.largest,
            AnswerContent::Acknowledgement => self.largest.min(LARGEST_ACKNOWLEDGEMENT),
        };
        match read_body(response, limit, &self.budget).await {
            Ok(arrived) => Ok(self.admitted(arrived)),
            Err(ResponseBodyError::TooLarge { limit }) if limit < self.largest => Ok(Err(AnswerRefusal::NoAcknowledgement { limit })),
            Err(ResponseBodyError::TooLarge { limit }) => Ok(Err(AnswerRefusal::TooLarge { limit })),
            Err(ResponseBodyError::NoRoom(ResponseBudgetSpent { capacity })) => Ok(Err(AnswerRefusal::NoRoom { capacity })),
            Err(ResponseBodyError::Broken(error)) => Err(error),
        }
    }

    /// `body`, which others read too, or read before: each reader holds the
    /// entities it reads as a text of its own, so each takes the room of it.
    ///
    /// # Errors
    ///
    /// Returns [`AnswerRefusal::NoRoom`] when the budget has no such room.
    pub(crate) fn for_one_reader(&self, body: &ResponseBody) -> AnswerText {
        body.held_again(&self.budget)
            .map_err(|ResponseBudgetSpent { capacity }| AnswerRefusal::NoRoom { capacity })
    }

    /// `arrived`, taking the room of what is made of it.
    ///
    /// # Errors
    ///
    /// Returns [`AnswerRefusal::TooManyValues`] for a text of more values than one
    /// answer may hold, and [`AnswerRefusal::NoRoom`] when the budget has no such
    /// room. A text that is no JSON is left to its reader, which says so.
    fn admitted(&self, arrived: ArrivedBody<'_>) -> AnswerText {
        let room = match count_values_within(arrived.bytes(), self.values) {
            Ok(values) => self.room_of(values),
            Err(ValueCensusError::Syntax(_)) => 0,
            Err(ValueCensusError::OverLimit { limit }) => return Err(AnswerRefusal::TooManyValues { limit }),
        };
        arrived
            .taking(room)
            .map_err(|ResponseBudgetSpent { capacity }| AnswerRefusal::NoRoom { capacity })
    }

    /// The room `values` take, and no more than the largest answer does, so that an
    /// answer within the limits always fits an empty budget.
    fn room_of(&self, values: JsonValueCount) -> usize {
        values.get().saturating_mul(VALUE_ROOM).min(self.largest)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_limits::{AnswerContent, AnswerLimits, LARGEST_ACKNOWLEDGEMENT},
        answer_refusal::AnswerRefusal,
    };
    use andromeda_configuration::{
        human_byte_size::HumanByteSize,
        schema::{federation::forwarding::ForwardingConfig, request_limits::RequestLimitsConfig},
    };

    /// Why an answer of `bytes` bytes asked for `content` is not read where one answer
    /// may hold `largest`.
    async fn refusal(largest: HumanByteSize, content: AnswerContent, bytes: usize) -> Option<AnswerRefusal> {
        let forwarding = ForwardingConfig {
            max_answer_body: largest,
            ..ForwardingConfig::default()
        };
        let limits = AnswerLimits::configured(&forwarding, &RequestLimitsConfig::default()).expect("sizes the platform addresses");
        let response = http::Response::new("x".repeat(bytes)).into();
        limits.read(response, content).await.expect("a body in memory arrives").err()
    }

    /// The setting is named only where raising it would let the answer in.
    #[tokio::test]
    async fn an_answer_without_data_is_refused_by_the_limit_that_holds_for_it() {
        let largest = HumanByteSize::mib(2);
        let past = LARGEST_ACKNOWLEDGEMENT + 1;
        let refused = refusal(largest, AnswerContent::Acknowledgement, past).await;
        pretty_assertions::assert_eq!(
            refused,
            Some(AnswerRefusal::NoAcknowledgement {
                limit: LARGEST_ACKNOWLEDGEMENT
            })
        );
        pretty_assertions::assert_eq!(refusal(largest, AnswerContent::Acknowledgement, LARGEST_ACKNOWLEDGEMENT).await, None);
        pretty_assertions::assert_eq!(refusal(largest, AnswerContent::Data, past).await, None);
        let small = refusal(HumanByteSize::b(100), AnswerContent::Acknowledgement, 101).await;
        pretty_assertions::assert_eq!(small, Some(AnswerRefusal::TooLarge { limit: 100 }));
    }
}
