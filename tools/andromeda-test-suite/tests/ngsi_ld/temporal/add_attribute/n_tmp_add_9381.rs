//! Instances written at the same moment under one instance id leave one.

use andromeda_test_suite::{
    broker,
    evolution_matcher::has_evolution,
    minted_instance_id::minted_instance_id,
    namespace::Namespace,
    room_readings::Room,
    shared_instance::HeldTemperatures,
};
use futures::future::join_all;
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, model::InstanceId};

/// How many writes are sent at once.
const WRITERS: u32 = 8;

/// Pins: eight Create or Update Temporal Evolution of a Room that does not exist, sent at the same moment, each with a
/// temperature of its own under one `instanceId`, leave one temperature, and eight more sent at the same moment to the
/// Room they created leave one again, for an `instanceId` of the client's own and for one in the form Andromeda makes up
/// Clause: 4.5.2.2, 4.5.7, 5.6.11.4, 5.6.12.4
#[gtest]
#[tokio::test]
async fn n_tmp_add_9381_instances_written_at_the_same_moment_under_one_id_leave_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let chosen = namespace.urn_text("instance", 1).parse::<InstanceId>()?;
    for (number, instance_id) in [(1, chosen), (2, minted_instance_id(1)?)] {
        let room = Room::of(&namespace, number)?;
        for round in ["creating the Room", "adding to it"] {
            let versions = (1..=WRITERS)
                .map(|writer| HeldTemperatures::default().named(&instance_id, i64::from(writer), writer))
                .collect::<Result<Vec<_>>>()?;
            for written in join_all(versions.iter().map(|version| version.hold(&broker, &room))).await {
                written?;
            }
            let retrieved = broker.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
            expect_that!(retrieved.body(), has_evolution("temperature", len(eq(1))), "{round} under {instance_id}");
        }
    }
    Ok(())
}
