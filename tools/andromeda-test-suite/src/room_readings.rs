//! Rooms given as the numeric readings of their Attributes, and the raw reads of one Room through Retrieve Temporal
//! Evolution and Query Temporal Evolution of Entities alike, for a test whose subject is which readings, spread over
//! brokers, Attributes and `datasetId`s, an answer is made of (clauses 5.7.3.4 and 5.7.4.4).

use crate::{broker::BrokerClient, namespace::Namespace, outcome::Upserted, raw_temporal};
use bytes::Bytes;
use googletest::prelude::*;
use http::Response;
use ngsi_ld::model::{DatasetId, EntityId, EntityTypeName, Input, Property, evolution::TemporalEntity};

/// The query parameters of the window every Room is read over, open from 2026-11-06.
pub const WINDOW: [(&str, &str); 2] = [("timerel", "after"), ("timeAt", "2026-11-06T00:00:00Z")];

/// One reading of an Attribute of a Room.
#[derive(Debug, Clone)]
pub struct Reading {
    /// The Attribute.
    attribute: &'static str,
    /// The number read.
    value: i64,
    /// The hour of 2026-11-06 it was observed at.
    hour: u32,
    /// The `datasetId` of the instance, none for the default one.
    dataset: Option<DatasetId>,
}

impl Reading {
    /// The default instance of `attribute` holding `value`, observed at `hour` o'clock.
    #[must_use]
    pub const fn new(attribute: &'static str, value: i64, hour: u32) -> Reading {
        Reading {
            attribute,
            value,
            hour,
            dataset: None,
        }
    }

    /// The same reading in the dataset `dataset`.
    #[must_use]
    pub fn within(self, dataset: &DatasetId) -> Reading {
        Reading {
            dataset: Some(dataset.clone()),
            ..self
        }
    }
}

/// A Room of a namespace.
#[derive(Debug, Clone)]
pub struct Room {
    /// Its identifier.
    pub id: EntityId,
    /// Its type.
    pub entity_type: EntityTypeName,
}

impl Room {
    /// The Room `number` of `namespace`.
    ///
    /// # Errors
    ///
    /// Returns the error of the identifier or the type when either is not valid.
    pub fn of(namespace: &Namespace, number: u32) -> Result<Room> {
        Ok(Room {
            id: namespace.urn("Room", number)?,
            entity_type: namespace.entity_type("Room")?,
        })
    }

    /// The evolution of the Room holding `readings`.
    ///
    /// # Errors
    ///
    /// Returns the error of the build when a member is not valid.
    pub fn evolution(&self, readings: &[Reading]) -> Result<TemporalEntity<Input>> {
        let mut evolution = TemporalEntity::builder().id(self.id.clone()).entity_type(self.entity_type.clone());
        for reading in readings {
            let instance = Property::builder(reading.value)
                .observed_at(format!("2026-11-06T{:02}:00:00Z", reading.hour).parse()?)
                .maybe_dataset_id(reading.dataset.clone());
            evolution = evolution.property(reading.attribute, instance);
        }
        Ok(evolution.build()?)
    }

    /// Creates the Room at `broker` with `readings`.
    ///
    /// # Errors
    ///
    /// Returns an error when the broker does not create it.
    pub async fn hold(&self, broker: &BrokerClient, readings: &[Reading]) -> Result<()> {
        broker.temporal().create_or_update(&self.evolution(readings)?).send().await?.created()?;
        Ok(())
    }

    /// Retrieves the Room, and queries it by its type and identifier, with `parameters`: each answer beside the
    /// `JSONPath` of the Room in it.
    ///
    /// # Errors
    ///
    /// Returns the error of a request that cannot be written, sent or answered.
    pub async fn read(&self, broker: &BrokerClient, parameters: &[(&str, &str)]) -> Result<[(Response<Bytes>, &'static str); 2]> {
        let id = self.id.to_string();
        let mut selecting = vec![("type", self.entity_type.as_str()), ("id", id.as_str())];
        selecting.extend(parameters);
        Ok([
            (raw_temporal::retrieve(broker, &self.id, parameters).await?, "$"),
            (raw_temporal::query(broker, &selecting).await?, "$[0]"),
        ])
    }
}
