//! How many instances a page of a history holds that the pages before it did not
//! (clauses 4.12 and 6.3.10).
//!
//! The rest of a window opens at the instant the last answer stopped at, which clause
//! 6.3.10 has both ranges name, so the instances at it are answered again. So are those
//! of an entity whose own page reached further than the one the walk goes on from, and
//! the Scopes in force. The pages of one entity are put together with each instance
//! once, and each counts once against what a request gathers.

use crate::temporal_answer_reading::ReadTemporalEntity;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_body::TemporalBody;
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// What tells the instances of a source apart: the entity, the Attribute, the dataset
/// and the instant on the Temporal Property of the query. Several at one instant are
/// told apart by how many there are.
type InstancePlace<'p> = (Option<&'p Identifier>, &'p str, Option<&'p Identifier>, Option<DateTime<Utc>>);

/// How many instances `page` holds that `gathered`, the pages before it, do not.
pub(crate) fn fresh_instances(page: &[ReadTemporalEntity], gathered: &[ReadTemporalEntity], timeproperty: TimeProp) -> usize {
    let mut fresh: HashMap<InstancePlace<'_>, usize> = HashMap::new();
    for place in places(page, timeproperty) {
        *fresh.entry(place).or_default() += 1;
    }
    for place in places(gathered, timeproperty) {
        if let Some(count) = fresh.get_mut(&place) {
            *count = count.saturating_sub(1);
        }
    }
    fresh.into_values().sum()
}

/// The place of every instance of `entities`, the Scope history among them; an
/// aggregate has none.
fn places(entities: &[ReadTemporalEntity], timeproperty: TimeProp) -> impl Iterator<Item = InstancePlace<'_>> {
    entities
        .iter()
        .filter_map(|read| match &read.body {
            TemporalBody::Evolution(entity) => Some((read.id.as_ref(), entity)),
            TemporalBody::Aggregated(_) => None,
        })
        .flat_map(|(id, entity)| entity.attribute_members().map(move |(name, attribute)| (id, name, attribute)))
        .flat_map(move |(id, name, attribute)| {
            attribute.instances().iter().map(move |instance| {
                let common = instance.common();
                (id, name, common.dataset_id.as_ref(), common.instant_on(timeproperty))
            })
        })
}
