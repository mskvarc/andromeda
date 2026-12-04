//! The POST queries the tests on a user `@context` that sets `@base` ask over the shared entity, and the checks on what
//! they answer (clauses 5.7.2.5 and 5.7.4).

use crate::{base_identifiers::BaseIdentifiers, broker::BrokerClient, problem::problem};
use googletest::{
    Result as TestResult,
    expect_that,
    matchers::{eq, len},
};
use http::StatusCode;
use ngsi_ld::{
    client::Received,
    http::{
        Page,
        headers::Accept,
        operation::{QueryMethod, SystemAttributes},
    },
    model::{Entity, ErrorType, NgsiLdMediaType, Output, evolution::TemporalEntity},
    query::temporal_query::{self, TemporalProperty},
};

impl BaseIdentifiers {
    /// Query Entities by POST for the shared entity through `client`, answered as `accept` states.
    ///
    /// # Errors
    ///
    /// Returns the failure of the call when the request cannot be sent or the answer is an error.
    pub async fn query_entities(&self, client: &BrokerClient, accept: NgsiLdMediaType) -> TestResult<Received<Page<Entity<Output>>>> {
        Ok(client
            .with_responses()
            .with_accept(Accept::new(accept))
            .entities()
            .query()
            .method(QueryMethod::Post)
            .entity_type(&self.entity_type)
            .ids(vec![self.e1.clone()])
            .send()
            .await?)
    }

    /// Query Temporal Evolution of Entities by POST on `modifiedAt` for the shared entity through `client`, answered
    /// as `accept` states and carrying system attributes.
    ///
    /// # Errors
    ///
    /// Returns the failure of the call when the request cannot be sent or the answer is an error.
    pub async fn query_evolutions(&self, client: &BrokerClient, accept: NgsiLdMediaType) -> TestResult<Received<Page<TemporalEntity<Output>>>> {
        Ok(client
            .with_responses()
            .with_accept(Accept::new(accept))
            .temporal()
            .query(temporal_query::after("2000-01-01T00:00:00Z".parse()?).time_property(TemporalProperty::ModifiedAt))
            .method(QueryMethod::Post)
            .entity_type(&self.entity_type)
            .ids(vec![self.e1.clone()])
            .system_attributes(SystemAttributes::Include)
            .send()
            .await?)
    }

    /// Requires `received` to hold the shared entity alone, typed as [`expect_entity`](Self::expect_entity) says and
    /// written as [`expect_normalized`](Self::expect_normalized) says.
    pub fn expect_entities(&self, received: &Received<Page<Entity<Output>>>, label: &str) {
        expect_that!(received.outcome.items(), len(eq(1)), "{label}");
        if let Some(entity) = received.outcome.items().first() {
            self.expect_entity(entity, label);
        }
        self.expect_normalized(&received.body, "$[0]", label);
    }

    /// Requires `received` to hold the evolution of the shared entity alone, typed as
    /// [`expect_evolution`](Self::expect_evolution) says and written as [`expect_temporal`](Self::expect_temporal)
    /// says.
    pub fn expect_evolutions(&self, received: &Received<Page<TemporalEntity<Output>>>, label: &str) {
        expect_that!(received.outcome.items(), len(eq(1)), "{label}");
        if let Some(evolution) = received.outcome.items().first() {
            self.expect_evolution(evolution, label);
        }
        self.expect_temporal(&received.body, "$[0]", label);
    }

    /// Requires Retrieve Entity of `e1` through `client` to answer 404 `ResourceNotFound`.
    pub async fn expect_absent(&self, client: &BrokerClient, label: &str) {
        let retrieved = client
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&self.e1)
            .send()
            .await;
        expect_that!(&retrieved, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{label}");
    }
}
