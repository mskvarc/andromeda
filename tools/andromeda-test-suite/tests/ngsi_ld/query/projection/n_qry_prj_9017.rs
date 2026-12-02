//! A deep page under pick leaves out every Entity no standing picked Attribute keeps.

use andromeda_test_suite::{broker, clock_wait::wait_past, namespace::Namespace, outcome::Done};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, Entity, EntityTypeName, Input, NgsiLdMediaType, Projected, Property, SimplifiedEntity, SimplifiedValue, Value},
    query::projection::Projection,
};

/// How many Vehicles the test writes.
const VEHICLES: u32 = 1_200;

/// How many Vehicles a page holds.
const PAGE: u32 = 100;

/// The Attributes a Vehicle is written with.
#[derive(Clone, Copy)]
enum Written {
    /// `name` alone, which `pick=speed,status` leaves with no member.
    NameAlone,
    /// An expiring `speed` alone, which leaves it no member once expired.
    ExpiringSpeed,
    /// An expiring `speed` beside a lasting `status`.
    ExpiringSpeedLastingStatus,
    /// A lasting `speed` and a lasting `status`.
    LastingSpeedAndStatus,
}

impl Written {
    /// What the Vehicle numbered `n` is written with.
    const fn of(n: u32) -> Written {
        if n.is_multiple_of(7) {
            Written::NameAlone
        } else if n.is_multiple_of(11) {
            Written::ExpiringSpeed
        } else if n.is_multiple_of(13) {
            Written::ExpiringSpeedLastingStatus
        } else {
            Written::LastingSpeedAndStatus
        }
    }

    /// The members `pick=speed,status` leaves the Vehicle once every expiring instance has expired, sorted; none for
    /// a Vehicle the page leaves out.
    const fn picked(self) -> &'static [&'static str] {
        match self {
            Written::NameAlone | Written::ExpiringSpeed => &[],
            Written::ExpiringSpeedLastingStatus => &["status"],
            Written::LastingSpeedAndStatus => &["speed", "status"],
        }
    }
}

/// The identifier suffix of the Vehicle numbered `n`, which its `status` and `name` also hold, so a projected Vehicle
/// that answers without its `id` still says which it is.
fn label(n: u32) -> String {
    format!("v{n:04}")
}

/// The Vehicle numbered `n` of the type `vehicle_type`, its expiring instances expiring at `expires_at`.
fn vehicle(namespace: &Namespace, vehicle_type: &EntityTypeName, n: u32, expires_at: &DateTime) -> Result<Entity<Input>> {
    let builder = Entity::builder().id(namespace.urn("Vehicle", label(n))?).entity_type(vehicle_type.clone());
    let expiring_speed = || Property::builder(n).expires_at(*expires_at);
    let written = match Written::of(n) {
        Written::NameAlone => builder.property("name", label(n)),
        Written::ExpiringSpeed => builder.property("speed", expiring_speed()),
        Written::ExpiringSpeedLastingStatus => builder.property("speed", expiring_speed()).property("status", label(n)),
        Written::LastingSpeedAndStatus => builder.property("speed", n).property("status", label(n)),
    };
    Ok(written.build()?)
}

/// The `status` each Vehicle of `page` answers with, in the page's order.
fn statuses(page: &[SimplifiedEntity<Projected>]) -> Vec<Option<SimplifiedValue>> {
    page.iter()
        .map(|vehicle| {
            vehicle
                .attributes
                .iter()
                .find_map(|(name, value)| (name.as_str() == "status").then_some(value))
                .cloned()
        })
        .collect()
}

/// The members each Vehicle of `page` answers with, sorted, in the page's order.
fn members(page: &[SimplifiedEntity<Projected>]) -> Vec<Vec<String>> {
    page.iter()
        .map(|vehicle| {
            let mut names: Vec<String> = vehicle.attributes.iter().map(|(name, _)| name.as_str().to_owned()).collect();
            names.sort();
            names
        })
        .collect()
}

/// Pins: over 1 200 Vehicles of which every seventh carries `name` alone, every eleventh an expiring `speed` alone and
/// every thirteenth an expiring `speed` beside a lasting `status`, Query Entities with pick=speed,status, limit 100
/// and offset 400 or 900, read once every expiring instance has expired, answers exactly the Vehicles a picked
/// Attribute still keeps, from that position on in identifier order, each with its standing picked members alone
/// Clause: 4.21, 4.22, 5.5.9, 5.7.2.5
#[gtest]
#[tokio::test]
async fn n_qry_prj_9017_a_deep_pick_page_leaves_out_every_entity_no_standing_picked_attribute_keeps() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let expiry = Utc::now() + TimeDelta::seconds(5);
    let expires_at: DateTime = expiry.format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?;
    let vehicles = (0..VEHICLES)
        .map(|n| vehicle(&namespace, &vehicle_type, n, &expires_at))
        .collect::<Result<Vec<Entity<Input>>>>()?;
    for batch in vehicles.chunks(1000) {
        broker.entities().batch_create(batch).send().await?.done()?;
    }
    wait_past(expiry.timestamp()).await;
    let kept: Vec<u32> = (0..VEHICLES).filter(|n| !Written::of(*n).picked().is_empty()).collect();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for offset in [400, 900] {
        let page = json
            .entities()
            .query_projected_simplified()
            .entity_type(&vehicle_type)
            .pick("speed,status".parse::<Projection>()?)
            .limit(PAGE)
            .offset(offset)
            .send()
            .await?;
        let expected: Vec<u32> = kept.iter().copied().skip(usize::try_from(offset)?).take(usize::try_from(PAGE)?).collect();
        let expected_statuses: Vec<Option<SimplifiedValue>> = expected.iter().map(|n| Some(SimplifiedValue::Value(Value::from(label(*n))))).collect();
        let expected_members: Vec<Vec<String>> = expected
            .iter()
            .map(|n| Written::of(*n).picked().iter().map(|member| (*member).to_owned()).collect())
            .collect();
        expect_that!(statuses(page.items()), eq(&expected_statuses), "offset {offset}");
        expect_that!(members(page.items()), eq(&expected_members), "offset {offset}");
    }
    Ok(())
}
