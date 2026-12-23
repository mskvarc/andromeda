//! The temperatures of a Room several brokers, or several writes, hold a version of one instance of, under one
//! `instanceId`, for a test whose subject is which version a history or a Snapshot holds (clauses 4.5.2.2, 4.5.5.3 and
//! 5.16.1.4).

use crate::{
    aggregation_matcher::{has_aggregate, period},
    attribute_matcher::any_attribute,
    broker::BrokerClient,
    captured_rooms::values,
    evolution_matcher::instances,
    namespace::Namespace,
    nth::nth,
    room_readings::Room,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        DatasetId,
        DateTime,
        Input,
        InstanceId,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query::{self, TemporalQuery},
    snapshot::SnapshotId,
};
use std::ops::Range;

/// One temperature of a Room.
#[derive(Debug, Clone)]
struct Temperature {
    /// The number read.
    value: i64,
    /// When it was observed.
    observed_at: DateTime,
    /// The `instanceId` it is written with, none for one its broker names.
    instance_id: Option<InstanceId>,
    /// Its `datasetId`, none for the default instance.
    dataset: Option<DatasetId>,
}

/// The temperatures one broker holds of a Room.
#[derive(Debug, Clone, Default)]
pub struct HeldTemperatures(Vec<Temperature>);

impl HeldTemperatures {
    /// These and the temperature `value` observed at `hour` o'clock.
    ///
    /// # Errors
    ///
    /// Returns the error of the instant for an hour no day has.
    pub fn at(mut self, value: i64, hour: u32) -> Result<HeldTemperatures> {
        self.0.push(Temperature {
            value,
            observed_at: on_the_day(hour * 3_600)?,
            instance_id: None,
            dataset: None,
        });
        Ok(self)
    }

    /// These and the version of the shared instance of `namespace` that is `value`, observed at `hour` o'clock.
    ///
    /// # Errors
    ///
    /// Returns the error of the identifier, or of the instant for an hour no day has.
    pub fn shared(self, namespace: &Namespace, value: i64, hour: u32) -> Result<HeldTemperatures> {
        self.named(&namespace.urn_text("instance", 1).parse()?, value, hour)
    }

    /// These and the version of the instance `instance_id` names that is `value`, observed at `hour` o'clock.
    ///
    /// # Errors
    ///
    /// Returns the error of the instant for an hour no day has.
    pub fn named(mut self, instance_id: &InstanceId, value: i64, hour: u32) -> Result<HeldTemperatures> {
        self.0.push(Temperature {
            value,
            observed_at: on_the_day(hour * 3_600)?,
            instance_id: Some(instance_id.clone()),
            dataset: None,
        });
        Ok(self)
    }

    /// These, the last of them in the dataset `dataset`.
    #[must_use]
    pub fn within(mut self, dataset: &DatasetId) -> HeldTemperatures {
        if let Some(last) = self.0.last_mut() {
            last.dataset = Some(dataset.clone());
        }
        self
    }

    /// These and a temperature of 0 observed at each of `seconds` after 09:00.
    ///
    /// # Errors
    ///
    /// Returns the error of the instant for a second past the day.
    pub fn each_second(mut self, seconds: Range<u32>) -> Result<HeldTemperatures> {
        for second in seconds {
            self.0.push(Temperature {
                value: 0,
                observed_at: on_the_day(9 * 3_600 + second)?,
                instance_id: None,
                dataset: None,
            });
        }
        Ok(self)
    }

    /// The evolution of `room` holding them.
    ///
    /// # Errors
    ///
    /// Returns the error of the build when a member is not valid.
    pub fn evolution(&self, room: &Room) -> Result<TemporalEntity<Input>> {
        let start = TemporalEntity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
        let evolution = self.0.iter().fold(start, |builder, temperature| {
            let property = Property::builder(temperature.value)
                .observed_at(temperature.observed_at)
                .maybe_dataset_id(temperature.dataset.clone());
            match &temperature.instance_id {
                Some(instance_id) => builder.identified("temperature", instance_id.clone(), property),
                None => builder.property("temperature", property),
            }
        });
        Ok(evolution.build()?)
    }

    /// Writes them into `room` at `broker`, which creates it or adds them to what it holds of it, in one write.
    ///
    /// # Errors
    ///
    /// Returns the error of the write.
    pub async fn hold(&self, broker: &BrokerClient, room: &Room) -> Result<()> {
        broker.temporal().create_or_update(&self.evolution(room)?).send().await?;
        Ok(())
    }
}

/// Requires `room` at `broker` to hold exactly the temperatures of `held`, each its number, the hour it was observed at
/// and the `instanceId` that names it.
///
/// # Errors
///
/// Returns the error of a read the broker refuses, or of an hour no day has.
pub async fn expect_held(broker: &BrokerClient, room: &Room, held: &[(i64, u32, &InstanceId)]) -> Result<()> {
    let read = broker.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
    let instances = instances(read.body(), "temperature").unwrap_or_default();
    expect_that!(instances, len(eq(held.len())));
    for (value, hour, instance_id) in held {
        expect_that!(
            instances,
            contains(any_attribute().value(*value).observed_at(on_the_day(hour * 3_600)?).instance_id(instance_id)).times(eq(1))
        );
    }
    Ok(())
}

/// The instant `second` seconds into 2026-11-06.
fn on_the_day(second: u32) -> Result<DateTime> {
    Ok(format!("2026-11-06T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60).parse()?)
}

/// Requires the Snapshot `id` at `broker` to hold `count` temperatures of `room`, and at each hour of `hours` the one
/// given beside it, or none.
///
/// # Errors
///
/// Returns the error of a read the broker refuses.
pub async fn expect_captured(broker: &BrokerClient, id: &SnapshotId, room: &Room, count: i64, hours: &[(u32, Option<i64>)]) -> Result<()> {
    let reader = broker.with_accept(Accept::any());
    let day = temporal_query::between(on_the_day(0)?, "2026-11-07T00:00:00Z".parse()?);
    let counted = reader
        .on_snapshot(id)
        .temporal()
        .query_aggregated(day.aggregation_methods([AggregationMethod::TotalCount]))
        .entity_type(&room.entity_type)
        .send()
        .await?;
    expect_that!(
        counted.items(),
        elements_are![has_aggregate(
            "temperature",
            AggregationMethod::TotalCount,
            all!(len(eq(1)), nth(0, period().value(count)))
        )]
    );
    for (hour, held) in hours {
        let within = TemporalQuery::between(on_the_day(hour * 3_600)?, on_the_day(hour * 3_600 + 60)?);
        let expected: Vec<_> = held.iter().map(|value| (room.id.clone(), vec![*value])).collect();
        expect_that!(
            values(reader.on_snapshot(id).temporal(), &room.entity_type, "temperature", within).await?,
            eq(&expected),
            "at {hour}:00"
        );
    }
    Ok(())
}
