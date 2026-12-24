//! The zones of a Room drawn from a seed, and the number of its speeds each zone was in effect at.
//!
//! The `zone` of the Room changes in three datasets, the default one among them, at instants ten minutes apart that the
//! datasets often share. Its `speed` is read every five minutes, at each of those instants and between them. Which zone
//! is in effect at a speed is told here as the documentation of the grouping tells it: of each dataset the latest
//! instance not after the speed stands, and of those the one observed last is in effect, the default instance before one
//! of a dataset and the datasets in the order of their identifiers where several were observed at once.
//!
//! Grouping is an Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
//! `groupedValues` format, and the `temporal_aggregation_grouping` extension adds them.

use crate::{namespace::Namespace, seeded_draw::drawn_from_seed};
use googletest::prelude::*;
use proptest::{collection::btree_map, prelude::Strategy};
use std::{cmp::Reverse, collections::BTreeMap};

/// The minutes between two instants a zone may change at.
const STEP: u32 = 10;

/// How many instants a zone may change at, from 06:00 on.
const CHANGES: u32 = 36;

/// How many speeds are read, from 06:00 on.
const SPEEDS: u32 = 72;

/// The minute of the day the history of the Room starts at.
const START: u32 = 360;

/// One instance of the `zone` of the Room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DrawnZone {
    /// The minute of the day it was observed at.
    minute: u32,
    /// Its dataset, 0 for the default one.
    dataset: u32,
    /// The number of the zone.
    zone: u32,
}

/// The history of the `zone` of a Room.
#[derive(Debug, Clone)]
pub struct DrawnZones(Vec<DrawnZone>);

/// The instant `minute` minutes into 2026-11-06.
fn at(minute: u32) -> String {
    format!("2026-11-06T{:02}:{:02}:00Z", minute / 60, minute % 60)
}

/// The minutes of the day the speeds are read at.
fn speed_minutes() -> impl Iterator<Item = u32> {
    (0..SPEEDS).map(|reading| START + reading * STEP / 2)
}

/// The member `speed` of the Room.
#[must_use]
pub fn speeds() -> String {
    let speeds: Vec<String> = speed_minutes()
        .map(|minute| format!(r#"{{"type": "Property", "value": {minute}, "observedAt": "{}"}}"#, at(minute)))
        .collect();
    format!(r#""speed": [{}]"#, speeds.join(", "))
}

impl DrawnZones {
    /// The zones drawn from `seed`, the same on every run: at most one instance of a dataset at an instant.
    ///
    /// # Errors
    ///
    /// Fails when the draw is rejected.
    pub fn drawn(seed: u64) -> Result<DrawnZones> {
        let zones = btree_map((0..CHANGES, 0..3_u32), 0..2_u32, 2..40);
        let drawn = drawn_from_seed(
            seed,
            &zones.prop_map(|zones| {
                zones
                    .into_iter()
                    .map(|((change, dataset), zone)| DrawnZone {
                        minute: START + change * STEP,
                        dataset,
                        zone,
                    })
                    .collect()
            }),
        )?;
        Ok(DrawnZones(drawn))
    }

    /// Every second instance beside the others, each part holding at least one.
    #[must_use]
    pub fn halves(&self) -> (DrawnZones, DrawnZones) {
        let half = |rest: usize| {
            DrawnZones(
                self.0
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(nth, _)| nth % 2 == rest)
                    .map(|(_, zone)| zone)
                    .collect(),
            )
        };
        (half(0), half(1))
    }

    /// The member `zone` holding the instances, their datasets those of `namespace`.
    #[must_use]
    pub fn member(&self, namespace: &Namespace) -> String {
        let instances: Vec<String> = self
            .0
            .iter()
            .map(|DrawnZone { minute, dataset, zone }| {
                let dataset = match dataset {
                    0 => String::new(),
                    named => format!(r#", "datasetId": "{}""#, namespace.urn_text("Dataset", named)),
                };
                format!(r#"{{"type": "Property", "value": "zone {zone}", "observedAt": "{}"{dataset}}}"#, at(*minute))
            })
            .collect();
        format!(r#""zone": [{}]"#, instances.join(", "))
    }

    /// The zone in effect at `minute`, `@none` before the first one.
    fn in_effect(&self, minute: u32) -> String {
        let not_after = |dataset: u32| {
            self.0
                .iter()
                .filter(move |zone| zone.dataset == dataset && zone.minute <= minute)
                .max_by_key(|zone| zone.minute)
        };
        (0..3)
            .filter_map(not_after)
            .min_by_key(|zone| (Reverse(zone.minute), zone.dataset))
            .map_or_else(|| "@none".to_owned(), |zone| format!("zone {}", zone.zone))
    }

    /// How many of the speeds from `opening` minutes into the day on each zone was in effect at.
    #[must_use]
    pub fn counts(&self, opening: u32) -> BTreeMap<String, f64> {
        let mut counts = BTreeMap::new();
        for minute in speed_minutes().filter(|minute| *minute >= opening) {
            *counts.entry(self.in_effect(minute)).or_default() += 1.0;
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    use crate::drawn_zones::{DrawnZone, DrawnZones};
    use googletest::prelude::*;

    #[gtest]
    fn the_last_zone_observed_is_in_effect_the_default_one_first() {
        let zones = [(420, 1, 1), (430, 2, 2), (430, 0, 3), (440, 1, 4)].map(|(minute, dataset, zone)| DrawnZone { minute, dataset, zone });
        let history = DrawnZones(zones.to_vec());
        for (minute, zone) in [(415, "@none"), (420, "zone 1"), (429, "zone 1"), (430, "zone 3"), (445, "zone 4")] {
            expect_that!(history.in_effect(minute), eq(zone), "at {minute}");
        }
    }

    #[gtest]
    fn a_seed_draws_one_history_whose_halves_make_it() -> Result<()> {
        let (drawn, again) = (DrawnZones::drawn(3)?, DrawnZones::drawn(3)?);
        expect_that!(drawn.0, eq(&again.0));
        let (first, second) = drawn.halves();
        expect_that!(first.0.len() + second.0.len(), eq(drawn.0.len()));
        verify_that!(second.0, not(is_empty()))
    }
}
