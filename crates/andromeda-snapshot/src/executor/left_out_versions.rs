//! The versions of an instance the sources hold in other datasets than the ones a
//! query names (clauses 4.5.5.3 and 5.7.4.4).
//!
//! Clause 5.7.4.4 merges what the holders answer and keeps the instances of the
//! named datasets afterwards. Where the more current version of an instance is in
//! another dataset, the merged entity has that one, and the query answers none of
//! the instance. The two versions can stand on different pages of a capture. What
//! names the version left out and dates it is therefore remembered, and every page
//! leaves out the older ones.

use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_entity::{document::instance_document::InstanceDocument, history::instance_recency::InstanceRecency};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{dataset_selector::DatasetFilter, temporal::window::TemporalWindow};
use std::{cmp::Ordering, collections::HashMap};

/// How current the version left out of each instance of an Attribute is.
type LeftOutInstances = HashMap<Identifier, InstanceRecency>;

/// The versions left out, by entity, Attribute and `instanceId`.
#[derive(Debug, Default)]
pub(super) struct LeftOutVersions(HashMap<Identifier, HashMap<AttributeName, LeftOutInstances>>);

/// Whether the instances of `mode` replace an older version another holder has. An
/// auxiliary source supplements the others alone (clause 4.3.6.2).
const fn replaces_versions(mode: ForwardingMode) -> bool {
    match mode {
        ForwardingMode::Inclusive | ForwardingMode::Exclusive | ForwardingMode::Redirect => true,
        ForwardingMode::Auxiliary => false,
    }
}

impl LeftOutVersions {
    /// The most current version `answers` hold in `window` of each instance outside
    /// `datasets`.
    pub(super) fn of<'a>(
        answers: impl IntoIterator<Item = &'a ForwardedTemporalEntities>,
        datasets: &DatasetFilter,
        window: TemporalWindow,
    ) -> LeftOutVersions {
        let mut versions = LeftOutVersions::default();
        let replacing = answers.into_iter().filter(|answer| replaces_versions(answer.mode));
        for document in replacing.flat_map(|answer| &answer.entities).filter_map(TemporalHistory::instances) {
            let Some(entity_id) = document.id() else {
                continue;
            };
            for (name, instance) in document.instances() {
                if let Some(instance_id) = instance.instance_id()
                    && is_left_out(name, instance, datasets)
                    && instance.lies_within(window)
                {
                    versions.note(entity_id, name, instance_id, InstanceRecency::of_document(instance));
                }
            }
        }
        versions
    }

    /// Remember the version `recency` dates unless a more current one is known.
    fn note(&mut self, entity_id: &Identifier, name: &AttributeName, instance_id: &Identifier, recency: InstanceRecency) {
        // clone: what is remembered outlives the answers
        let attributes = self.0.entry(entity_id.clone()).or_default();
        let known = attributes.entry(name.clone()).or_default().entry(instance_id.clone()).or_insert(recency);
        if recency.order(known) == Ordering::Greater {
            *known = recency;
        }
    }

    /// Leave out of `history`, a part of an entity, the instances of which a more
    /// current version is left out of the query.
    pub(super) fn leave_out_replaced(&self, history: &mut TemporalHistory) {
        let TemporalHistory::Instances(document) = history else {
            return;
        };
        let Some(attributes) = document.id().and_then(|entity_id| self.0.get(entity_id)) else {
            return;
        };
        document.narrow_instances(|name, instance| {
            let left_out = attributes.get(name).zip(instance.instance_id()).and_then(|(versions, id)| versions.get(id));
            left_out.is_none_or(|left_out| left_out.order(&InstanceRecency::of_document(instance)) != Ordering::Greater)
        });
    }

    /// Leave out of the parts `answers` hold what [`LeftOutVersions::leave_out_replaced`]
    /// does. What an auxiliary source has is no version another replaces.
    pub(super) fn leave_out_of_answers(&self, answers: &mut [ForwardedTemporalEntities]) {
        for answer in answers.iter_mut().filter(|answer| replaces_versions(answer.mode)) {
            for history in &mut answer.entities {
                self.leave_out_replaced(history);
            }
        }
    }
}

/// Whether `instance`, of the Attribute `name`, is of none of `datasets`. The Scope
/// has no `datasetId` (clause 4.18).
pub(super) fn is_left_out(name: &AttributeName, instance: &InstanceDocument, datasets: &DatasetFilter) -> bool {
    !name.is_scope() && !datasets.selects(instance.dataset_id())
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{answer, at, identifier, recorded},
        left_out_versions::LeftOutVersions,
        page_fixture::{LEVEL, level, named, property},
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_model::{
        registration::forwarding_mode::ForwardingMode,
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetFilter,
        temporal::window::{TemporalWindow, TimeInterval},
    };
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    /// The level `value` of the instance `name` on `day`, in the dataset `dataset`.
    fn shared(value: i64, day: u32, name: &str, dataset: &str) -> Value {
        let mut level = named(property(value, day), name);
        level["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset}]);
        level
    }

    /// Vehicle `number` with `levels`.
    fn part(number: u32, levels: &[Value]) -> TemporalDocument {
        recorded(number, &json!({LEVEL: levels}))
    }

    /// The versions a source registered in `mode` answers outside `urn:ds:a` of
    /// vehicle 1, since day 3.
    fn left_out(mode: ForwardingMode, levels: &[Value]) -> LeftOutVersions {
        let answers = [ForwardedTemporalEntities {
            mode,
            ..answer(vec![part(1, levels)])
        }];
        let datasets = DatasetFilter::NamedOnly(vec!["urn:ds:a".parse().expect("an identifier")]);
        let window = TemporalWindow::builder()
            .interval(TimeInterval::After(at(3)))
            .timeproperty(TimeProp::Observed)
            .build();
        LeftOutVersions::of(&answers, &datasets, window)
    }

    /// The levels `history` holds, by day and value.
    fn levels(history: &TemporalHistory) -> Vec<(u32, i64)> {
        let instances = history.instances().into_iter().flat_map(TemporalDocument::instances);
        instances.map(|(_, instance)| level(instance)).collect()
    }

    /// Clause 4.5.5.3: the version observed later replaces the others of its
    /// instance, and no other instance.
    #[test]
    fn a_part_loses_the_older_versions_of_what_is_left_out() {
        let other = "urn:ds:b";
        let versions = left_out(
            ForwardingMode::Inclusive,
            &[shared(1, 5, "x", other), shared(2, 9, "x", other), shared(3, 7, "x", other)],
        );
        for (day, kept) in [(8, vec![]), (9, vec![(9, 6)]), (10, vec![(10, 6)])] {
            let mut history = TemporalHistory::Instances(part(1, &[shared(6, day, "x", "urn:ds:a")]));
            versions.leave_out_replaced(&mut history);
            assert_eq!(levels(&history), kept, "day {day}");
            assert_eq!(history.id(), Some(&identifier(1)), "an entity stays without an instance");
        }
        for (label, untouched) in [
            ("another instance", part(1, &[shared(6, 4, "y", "urn:ds:a")])),
            ("another entity", part(2, &[shared(6, 4, "x", "urn:ds:a")])),
            ("an instance without a name", part(1, &[property(6, 4)])),
        ] {
            let mut untouched = TemporalHistory::Instances(untouched);
            versions.leave_out_replaced(&mut untouched);
            assert_eq!(levels(&untouched), [(4, 6)], "{label}");
        }
    }

    /// Clause 5.7.4.4 merges the instances of the window, and those of the named
    /// datasets are left in the query. An auxiliary source supplements what the
    /// others have and replaces nothing (clause 4.3.6.2).
    #[test]
    fn what_replaces_no_version_is_not_remembered() {
        for (label, mode, level) in [
            ("before the window", ForwardingMode::Inclusive, shared(1, 2, "x", "urn:ds:b")),
            ("in the named dataset", ForwardingMode::Inclusive, shared(1, 9, "x", "urn:ds:a")),
            ("of an auxiliary source", ForwardingMode::Auxiliary, shared(1, 9, "x", "urn:ds:b")),
        ] {
            assert!(left_out(mode, &[level]).0.is_empty(), "{label}");
        }
    }

    /// The merge adds an instance of an auxiliary source by the instant it stands at,
    /// whatever its `instanceId`.
    #[test]
    fn an_auxiliary_part_keeps_an_older_version() {
        let versions = left_out(ForwardingMode::Exclusive, &[shared(2, 9, "x", "urn:ds:b")]);
        for (mode, kept) in [(ForwardingMode::Auxiliary, vec![(5, 1)]), (ForwardingMode::Redirect, vec![])] {
            let mut answers = [ForwardedTemporalEntities {
                mode,
                ..answer(vec![part(1, &[shared(1, 5, "x", "urn:ds:a")])])
            }];
            versions.leave_out_of_answers(&mut answers);
            assert_eq!(levels(&answers[0].entities[0]), kept, "{mode:?}");
        }
    }
}
