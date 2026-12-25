//! A temporal query under an `EntityMap` is answered with the mapped histories its own idPattern matches.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, QueryMethod, ResultsCount},
    },
    model::{Property, evolution::TemporalEntity},
    query::temporal_query,
};

/// Pins: Query Temporal Evolution of Entities under an `EntityMap` of Vehicles a-1, a-2 and b-1, with an `idPattern` that
/// names the a or the b ones, answers and counts the mapped Vehicles it matches. One that names c-1, which was created after
/// the map, answers none of a count of 0, and with no `idPattern` all three are answered then, through GET and through POST
/// Clause: 5.5.14, 5.7.4.4, 6.24.3.1, 6.3.13
/// Recorded: clause 5.5.14 excepts "the specification of Entity identifiers" from what a request under a map repeats
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9898_a_temporal_follow_up_naming_a_pattern_is_answered_with_the_mapped_histories_it_matches() -> Result<()> {
    let reading = broker::front()?.with_accept(Accept::any());
    let temporal = reading.temporal();
    for method in [QueryMethod::Get, QueryMethod::Post] {
        let namespace = Namespace::fresh();
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let evolution = |name: &str| -> Result<_> {
            Ok(TemporalEntity::builder()
                .id(namespace.urn("Vehicle", name)?)
                .entity_type(vehicle_type.clone())
                .property("speed", Property::builder(50).observed_at("2026-11-06T08:00:00Z".parse()?))
                .build()?)
        };
        for name in ["a-1", "a-2", "b-1"] {
            temporal.create_or_update(&evolution(name)?).send().await?.created()?;
        }
        let from = "2026-11-06T00:00:00Z".parse()?;
        let query = || {
            temporal
                .query(temporal_query::after(from))
                .method(method)
                .entity_type(&vehicle_type)
                .count(ResultsCount::Include)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.items(), len(eq(3)), "{method:?}");
        let reused = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());
        temporal.create_or_update(&evolution("c-1")?).send().await?.created()?;

        for (pattern, named) in [
            (Some("a-.*"), vec!["a-1", "a-2"]),
            (Some("b-.*"), vec!["b-1"]),
            (Some("c-.*"), vec![]),
            (None, vec!["a-1", "a-2", "b-1"]),
        ] {
            let id_pattern = pattern.map(|tail| namespace.id_pattern_ending("Vehicle", tail)).transpose()?;
            let page = query().maybe_id_pattern(id_pattern).entity_map(&reused).send().await?;
            let answered: Vec<_> = page.items().iter().map(|vehicle| vehicle.id.clone()).collect();
            let expected = named.iter().map(|name| Ok(namespace.urn("Vehicle", name)?)).collect::<Result<Vec<_>>>()?;
            expect_that!(answered, container_eq(expected), "{method:?}, {pattern:?}");
            expect_that!(page.total(), some(eq(u64::try_from(named.len())?)), "{method:?}, {pattern:?}");
        }
    }
    Ok(())
}
