//! The Rooms the tests of a projected aggregated temporal read write, the hour they are aggregated over, the clause 4.21
//! lists the reads carry, and the members an answer holds of a Room (clauses 4.5.19, 5.7.3.5 and 5.7.4.5).
//!
//! Every Room observes a `temperature`, a `humidity` and a `name` holding a string, all at 2026-11-06T08:00:00Z.

use googletest::prelude::*;
use ngsi_ld::{
    model::{
        EntityId,
        EntityTypeName,
        Input,
        Projected,
        Property,
        evolution::{AggregatedTemporalEntity, AggregationMethod, TemporalEntity},
    },
    query::{
        projection::Projection,
        temporal_query::{self, builders::TemporalQueryBuilder},
    },
};

/// The clause 4.21 lists of one read.
#[derive(Debug, Clone, Default)]
pub struct Lists {
    /// The members kept, every one when absent.
    pub pick: Option<Projection>,
    /// The members removed, none when absent.
    pub omit: Option<Projection>,
}

impl Lists {
    /// The lists of a read keeping `members` alone.
    ///
    /// # Errors
    ///
    /// Returns the error of the projection when `members` is no list of member names.
    pub fn picking(members: &str) -> Result<Lists> {
        Ok(Lists {
            pick: Some(members.parse()?),
            omit: None,
        })
    }

    /// The lists of a read removing `members`.
    ///
    /// # Errors
    ///
    /// Returns the error of the projection when `members` is no list of member names.
    pub fn omitting(members: &str) -> Result<Lists> {
        Ok(Lists {
            pick: None,
            omit: Some(members.parse()?),
        })
    }

    /// The same lists, removing `members` too.
    ///
    /// # Errors
    ///
    /// Returns the error of the projection when `members` is no list of member names.
    pub fn but(self, members: &str) -> Result<Lists> {
        Ok(Lists {
            omit: Some(members.parse()?),
            ..self
        })
    }
}

/// The evolution of the Room `id` observing `temperature`, `humidity` and the `name` "Lab" at 08:00.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn room(id: &EntityId, entity_type: &EntityTypeName, temperature: i64, humidity: i64) -> Result<TemporalEntity<Input>> {
    let observed = "2026-11-06T08:00:00Z";
    Ok(TemporalEntity::builder()
        .id(id.clone())
        .entity_type(entity_type.clone())
        .property("temperature", Property::builder(temperature).observed_at(observed.parse()?))
        .property("humidity", Property::builder(humidity).observed_at(observed.parse()?))
        .property("name", Property::builder("Lab").observed_at(observed.parse()?))
        .build()?)
}

/// The temporal query from 2026-11-06T00:00:00Z on, aggregated by `method` per hour.
///
/// # Errors
///
/// Returns the error of the instant or of the period, which are both valid.
pub fn hourly(method: AggregationMethod) -> Result<TemporalQueryBuilder> {
    Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)
        .aggregation_methods([method])
        .aggregation_period("PT1H".parse()?))
}

/// The names of the members `entity` holds, `@context` aside: `id` and `type` first, then the attributes by name.
#[must_use]
pub fn members(entity: &AggregatedTemporalEntity<Projected>) -> Vec<&str> {
    let mut attributes: Vec<&str> = entity.attributes.keys().map(AsRef::as_ref).collect();
    attributes.sort_unstable();
    let id = entity.id.as_ref().map(|_| "id");
    let entity_type = entity.entity_type.as_ref().map(|_| "type");
    id.into_iter().chain(entity_type).chain(attributes).collect()
}
