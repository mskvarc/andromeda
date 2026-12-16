//! The Building whose `street` `LanguageProperty` the tests of a language filter read under an `@context` setting a
//! default language or base direction (clause 4.15): `street` holds `fr` "Grand Place" and `en` "Great Square", and
//! optionally an `@none` entry. Its Temporal Evolution holds that `street` observed on each of [`OBSERVED`].

use crate::{
    broker::BrokerClient,
    json_literal_contexts::Terms,
    namespace::Namespace,
    outcome::{Done, Upserted},
};
use googletest::Result as TestResult;
use ngsi_ld::model::{DateTime, Entity, EntityId, EntityTypeName, LanguageMap, LanguageProperty, evolution::TemporalEntity};

/// The `@context` defaults a read is made under: the default language `fr`, then the default base direction `rtl`.
pub const DEFAULTS: [Terms; 2] = [Terms::Language, Terms::Direction];

/// The `fr` entry of `street`.
pub const FRENCH: &str = "Grand Place";

/// The `en` entry of `street`.
pub const ENGLISH: &str = "Great Square";

/// The instants each instance of an evolution's `street` is observed at.
pub const OBSERVED: [&str; 2] = ["2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z"];

/// A created Building.
#[derive(Debug)]
pub struct StreetBuilding {
    /// Its identifier.
    pub id: EntityId,
    /// Its type, which no other test's Entity has.
    pub entity_type: EntityTypeName,
}

impl StreetBuilding {
    /// Creates `Building:{ns}-<suffix>` on `broker`, its `street` holding the `fr` and `en` entries and, when `none`
    /// names one, an `@none` entry.
    ///
    /// # Errors
    ///
    /// Returns the error of an identifier, a language map, an entity or a create that fails.
    pub async fn create(broker: &BrokerClient, namespace: &Namespace, suffix: &str, none: Option<&str>) -> TestResult<StreetBuilding> {
        let id = namespace.urn("Building", suffix)?;
        let entity_type = namespace.entity_type("Building")?;
        let entries = [Some(("fr", FRENCH)), Some(("en", ENGLISH)), none.map(|text| ("@none", text))];
        let building = Entity::builder()
            .id(id.clone())
            .entity_type(entity_type.clone())
            .language_property("street", LanguageProperty::builder(LanguageMap::try_from_pairs(entries.into_iter().flatten())?))
            .build()?;
        broker.entities().create(&building).send().await?.done()?;
        Ok(StreetBuilding { id, entity_type })
    }

    /// Creates the Temporal Evolution of `Building:{ns}-<suffix>` on `broker`, its `street` holding the `fr` and `en`
    /// entries observed on each of [`OBSERVED`].
    ///
    /// # Errors
    ///
    /// Returns the error of an identifier, an instant, a language map, an evolution or a create that fails.
    pub async fn create_evolution(broker: &BrokerClient, namespace: &Namespace, suffix: &str) -> TestResult<StreetBuilding> {
        let id = namespace.urn("Building", suffix)?;
        let entity_type = namespace.entity_type("Building")?;
        let mut evolution = TemporalEntity::builder().id(id.clone()).entity_type(entity_type.clone());
        for observed in OBSERVED {
            let street = LanguageMap::try_from_pairs([("fr", FRENCH), ("en", ENGLISH)])?;
            evolution = evolution.language_property("street", LanguageProperty::builder(street).observed_at(observed.parse::<DateTime>()?));
        }
        broker.temporal().create_or_update(&evolution.build()?).send().await?.created()?;
        Ok(StreetBuilding { id, entity_type })
    }
}
