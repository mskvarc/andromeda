//! The hourly average of one attribute of a Room several brokers may hold, read through Retrieve Temporal Evolution and
//! Query Temporal Evolution of Entities alike, and the Rooms and registrations those reads run over (clauses 4.5.19,
//! 5.7.3.4 and 5.7.4.4).

use crate::{
    aggregation_matcher::{has_aggregate, period},
    broker::BrokerClient,
    namespace::Namespace,
    nth::nth,
    projected_rooms::{Lists, hourly},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        EntityId,
        EntityTypeName,
        Input,
        Property,
        evolution::{AggregationMethod, TemporalAttributeName, TemporalEntity},
    },
    query::EntitySplitting,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationManagementInfo},
};
use url::Url;

/// How one average is asked for.
#[derive(Debug, Clone, Default)]
pub struct AskedAverage {
    /// The clause 4.21 lists of the reads.
    pub lists: Lists,
    /// The attributes the reads name in `attrs`, none when empty.
    pub attrs: Vec<TemporalAttributeName>,
    /// The `splitEntities` of the query.
    pub splitting: Option<EntitySplitting>,
}

impl AskedAverage {
    /// The reads carrying `lists`.
    #[must_use]
    pub const fn under(lists: Lists) -> AskedAverage {
        AskedAverage {
            lists,
            attrs: Vec::new(),
            splitting: None,
        }
    }

    /// The reads naming `attrs`.
    #[must_use]
    pub fn naming(attrs: Vec<TemporalAttributeName>) -> AskedAverage {
        AskedAverage {
            attrs,
            ..AskedAverage::default()
        }
    }
}

/// Requires Retrieve and Query of the Room `id`, asked as `asked`, to answer the one hourly average `average` of
/// `attribute`, each without an `NGSILD-Warning`.
///
/// # Errors
///
/// Returns an error when a read is refused or the query answers no Room.
pub async fn expect_average(
    broker: &BrokerClient,
    (id, entity_type): (&EntityId, &EntityTypeName),
    asked: &AskedAverage,
    attribute: &str,
    average: i64,
) -> Result<()> {
    let reading = broker.with_heads().with_accept(Accept::any());
    let attrs = (!asked.attrs.is_empty()).then(|| asked.attrs.clone());
    let answers = || has_aggregate(attribute, AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(average))));
    let retrieved = reading
        .temporal()
        .retrieve_projected_aggregated(id)
        .selection(hourly(AggregationMethod::Avg)?)
        .maybe_pick(asked.lists.pick.clone())
        .maybe_omit(asked.lists.omit.clone())
        .maybe_attrs(attrs.clone())
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), answers(), "retrieved under {asked:?}");
    expect_that!(retrieved.head.headers().get("ngsild-warning"), none(), "retrieved under {asked:?}");
    let queried = reading
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(entity_type)
        .ids([id.clone()])
        .maybe_pick(asked.lists.pick.clone())
        .maybe_omit(asked.lists.omit.clone())
        .maybe_attrs(attrs)
        .maybe_split_entities(asked.splitting)
        .send()
        .await?;
    expect_that!(queried.outcome.items(), len(eq(1)), "queried under {asked:?}");
    expect_that!(queried.outcome.items().first().or_fail()?, answers(), "queried under {asked:?}");
    expect_that!(queried.head.headers().get("ngsild-warning"), none(), "queried under {asked:?}");
    Ok(())
}

/// The evolution of the Room `id` with the `temperature` observed `minute` minutes past 08:00.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn temperature_at(id: &EntityId, entity_type: &EntityTypeName, minute: u32, temperature: i64) -> Result<TemporalEntity<Input>> {
    Ok(TemporalEntity::builder()
        .id(id.clone())
        .entity_type(entity_type.clone())
        .property(
            "temperature",
            Property::builder(temperature).observed_at(format!("2026-11-06T08:{minute:02}:00Z").parse()?),
        )
        .build()?)
}

/// The evolution of the Room `id` with the `temperature` observed at 08:00 and a `load` recorded in kilograms and then in
/// grams within the hour, which no average can combine.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn mixing_units(id: &EntityId, entity_type: &EntityTypeName, temperature: i64) -> Result<TemporalEntity<Input>> {
    Ok(TemporalEntity::builder()
        .id(id.clone())
        .entity_type(entity_type.clone())
        .property("temperature", Property::builder(temperature).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property(
            "load",
            Property::builder(5).unit_code("KGM".parse()?).observed_at("2026-11-06T08:00:00Z".parse()?),
        )
        .property(
            "load",
            Property::builder(7).unit_code("GRM".parse()?).observed_at("2026-11-06T08:30:00Z".parse()?),
        )
        .build()?)
}

/// The inclusive registration of the Rooms of `namespace` at `endpoint` for both temporal reads, held back for
/// `cooldown` milliseconds after a failure when it names one.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn rooms_at(namespace: &Namespace, endpoint: Url, cooldown: Option<u32>) -> Result<CSourceRegistration<Input>> {
    numbered_rooms_at(namespace, 1, endpoint, cooldown)
}

/// The registration [`rooms_at`] makes, as the registration `number` of the namespace, for a test with several sources.
///
/// # Errors
///
/// As for [`rooms_at`].
pub fn numbered_rooms_at(namespace: &Namespace, number: u32, endpoint: Url, cooldown: Option<u32>) -> Result<CSourceRegistration<Input>> {
    let management = cooldown
        .map(|milliseconds| RegistrationManagementInfo::builder().cooldown(milliseconds).build())
        .transpose()?;
    Ok(CSourceRegistration::builder(endpoint)
        .id(namespace.registration_id(number)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("Room")?).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .maybe_management(management)
        .build()?)
}
