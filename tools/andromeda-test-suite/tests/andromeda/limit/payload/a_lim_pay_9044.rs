//! A geometry held under a term that redefines `hasValue`, at the position budget, is created.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    held_geometry::HeldGeometry,
    namespace::Namespace,
    outcome::Done,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: Create Entity of an Entity whose `GeoProperty` holds a `MultiPoint` of as many positions as the budget under a
/// term its body `@context` defines for `hasValue` typed `@id` is created: holding the geometry held as written to the
/// position budget refuses nothing the budget admits
/// Clause: 6.3.2, 5.6.1
/// Recorded: ETSI GS CIM 009 sets no size for a geometry; Andromeda budgets the positions of one geometry (100,000 on
/// the front broker)
#[gtest]
#[tokio::test]
async fn a_lim_pay_9044_a_held_geometry_at_the_position_budget_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::Position)?;
    let probe_id = namespace.urn("Probe", "held-geometry-within")?;
    let body = HeldGeometry::MultiPoint.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "zone", budget)?;
    let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(created.answered_status(), some(eq(StatusCode::CREATED)));
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
