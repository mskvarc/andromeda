//! A key into a value a source alone holds groups the readings held here.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    forwarded_query::query_values,
    grouped_averages::{expect_averages, expect_no_group},
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, answer, hold, source},
};
use googletest::prelude::*;
use http::Method;

/// Pins: over a Room whose speeds 10, 20 and 30 the broker holds and whose address, first in Delft with the sub-Attribute
/// district, the `unitCode`, the `valueType` and the `expiresAt` of its own and then without any of them, a source alone holds,
/// Retrieve and Query as `groupedValues` with attrs=speed answer for each key into the first address the average 20 under
/// its value and 20 under `@none`, for aggrGroupBy=address[city],address[street] three groups of two levels, and for the
/// object at address[owner] 400 `BadRequestData` naming the key, and no request to the source names a grouping or another
/// Attribute than address or speed
/// Clause: 4.9, 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The source is asked for the whole
/// Attribute, whatever the key reads of it, and the path is applied here
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9043_a_key_into_a_value_a_source_holds_groups_the_readings_held_here() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    hold(&broker, &room, SPEEDS).await?;
    let addresses = r#""address": [
        {"type": "Property", "value": {"city": "Delft", "street": "Markt", "owner": {"name": "Ann"}}, "observedAt": "2026-11-06T08:00:00Z",
            "unitCode": "C62", "valueType": "PostalAddress", "expiresAt": "2099-01-01T00:00:00Z",
            "district": {"type": "Property", "value": "Centre", "observedAt": "2026-11-06T06:00:00Z",
                "label": {"type": "LanguageProperty", "languageMap": {"en": "centre", "nl": "centrum"}}}},
        {"type": "Property", "value": {"street": "Plein"}, "observedAt": "2026-11-06T10:00:00Z"}]"#;
    answer(&source, &room, "address", "after", addresses).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (key, group) in [
        ("address[city]", "Delft"),
        ("address[owner.name]", "Ann"),
        ("address.district", "Centre"),
        ("address.district.observedAt", "2026-11-06T06:00:00Z"),
        ("address.district.label[nl]", "centrum"),
        ("address.unitCode", "C62"),
        ("address.valueType", "PostalAddress"),
        ("address.expiresAt", "2099-01-01T00:00:00Z"),
    ] {
        expect_averages(&broker, &room, key, &[("@none", 20.0), (group, 20.0)]).await?;
    }
    let nested = [("@none / @none", 10.0), ("Delft / Markt", 20.0), ("@none / Plein", 30.0)];
    expect_averages(&broker, &room, "address[city],address[street]", &nested).await?;
    expect_no_group(&broker, &room, "address[owner]", ("BadRequestData", "address[owner]")).await?;
    for path in [
        "/a/ngsi-ld/v1/temporal/entities".to_owned(),
        format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id),
    ] {
        let forwarded = source.received_on(Method::GET, &path).await?;
        expect_that!(forwarded, not(is_empty()), "{path}");
        for request in &forwarded {
            expect_that!(query_values(request, "aggrGroupBy"), is_empty(), "{path}");
            expect_that!(
                query_values(request, "attrs"),
                each(any![eq("address"), eq("speed"), eq("speed,address")]),
                "{path}"
            );
        }
    }
    Ok(())
}
