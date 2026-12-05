//! A rare JSON literal among many Vehicles is answered by the keyed read of a q equality and of a q ordering.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, value::json_literal, vehicle_fleet::create_current};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Number, Value},
    query::{Locality, q},
};

/// The Vehicles of the fleet, past the Entities a page walks before it reads a term's keys.
const VEHICLES: u32 = 6_000;

/// One Vehicle in this many holds its `level` as the JSON literal 5, every other the number 1.
const LITERAL_EVERY: u32 = 1_500;

/// Pins: among 6 000 Vehicles of one type whose `level` is the number 1, the four whose `level` is the JSON literal 5
/// are what Query Entities by that type answers with q level==5 and with q level>3, in identifier order
/// Clause: 4.9, 4.5.24.2, 5.7.2
/// Recorded: Andromeda deployment, not v1.9.1: a type this large is not walked, so each query reads the keys of its
/// term, the typed value index and the JSON literals of the attribute apart
#[gtest]
#[tokio::test]
async fn a_qry_ent_9750_a_rare_json_literal_in_a_large_fleet_is_read_by_the_keyed_term() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let mut vehicles = Vec::new();
    let mut literal = Vec::new();
    for index in 0..VEHICLES {
        let id = namespace.urn("Vehicle", format!("{index:05}"))?;
        let level = if index % LITERAL_EVERY == 0 {
            literal.push(id.clone());
            json_literal(Value::Number("5".parse::<Number>()?))
        } else {
            Value::Number("1".parse::<Number>()?)
        };
        vehicles.push(Entity::builder().id(id).entity_type(vehicle_type.clone()).property("level", level).build()?);
    }
    create_current(broker.entities(), &vehicles).await?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for term in [q::attr("level").eq(5), q::attr("level").gt(3)] {
        let page = json
            .entities()
            .query()
            .entity_type(&vehicle_type)
            .q(term)
            .locality(Locality::Local)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(&literal));
    }
    Ok(())
}
