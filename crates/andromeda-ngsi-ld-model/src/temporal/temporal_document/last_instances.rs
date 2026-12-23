//! Which instances of a Temporal Evolution `lastN` keeps (Table 5.2.21-1,
//! clauses 5.7.3.4 and 5.7.4.4).
//!
//! The evolution merged of several holders is cut here, whether it is held whole
//! or read page after page from its most recent instance on, so both keep the
//! same instances.

use crate::temporal::temporal_document::TemporalDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use std::{cmp::Reverse, num::NonZeroU32};

/// How many instances of each attribute the pages of one evolution kept so far,
/// the most recent page first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptInstances {
    /// The attributes an instance of was kept, each once, with how many were.
    counts: Vec<(AttributeName, usize)>,
}

impl KeptInstances {
    /// How many instances of `name` were kept.
    fn of(&self, name: &AttributeName) -> usize {
        self.counts.iter().find(|(kept, _)| kept == name).map_or(0, |(_, count)| *count)
    }

    /// Count every instance `page` holds, its Scope history aside.
    fn count(&mut self, page: &TemporalDocument) {
        for (name, member) in page.entity().attributes().iter().filter(|(name, _)| !is_scope(name)) {
            let instances = member.instances().len();
            match self.counts.iter_mut().find(|(kept, _)| kept == name) {
                Some((_, count)) => *count = count.saturating_add(instances),
                None if instances > 0 => self.counts.push((name.clone(), instances)), // clone: the count outlives the page
                None => {}
            }
        }
    }
}

impl TemporalDocument {
    /// Keep, for every attribute, the `last_n` instances with the most recent
    /// instant on `timeproperty`, in ascending order of it: clause 5.7.3.4
    /// fixes which instants are kept, never the order of the response, and
    /// every response lists its instances oldest first. An instance with no
    /// instant there is left out: clause 5.7.3.4 has `lastN` "correspond to
    /// the last n timestamps [...] of the temporal property", and it has none.
    pub fn keep_last(&mut self, timeproperty: TimeProp, last_n: NonZeroU32) {
        let keep = instance_count(last_n);
        self.keep_most_recent(timeproperty, |_| Some(keep));
    }

    /// Keep of this page, which holds every instance of its stretch of the time
    /// axis, what [`TemporalDocument::keep_last`] keeps there of the evolution
    /// whose more recent pages kept `kept`, and count it in.
    ///
    /// The Scope history is kept whole and counts nothing: a Scope is valid over
    /// a span rather than at an instant (clause 4.18).
    pub fn keep_last_after(&mut self, kept: &mut KeptInstances, timeproperty: TimeProp, last_n: NonZeroU32) {
        let keep = instance_count(last_n);
        self.keep_most_recent(timeproperty, |name| (!is_scope(name)).then(|| keep.saturating_sub(kept.of(name))));
        kept.count(self);
    }

    /// Keep, of every attribute `room` gives a number for, that many of its most
    /// recent instances on `timeproperty`, in ascending order of it, and every
    /// instance of any other attribute.
    fn keep_most_recent(&mut self, timeproperty: TimeProp, room: impl Fn(&AttributeName) -> Option<usize>) {
        self.reshape_instances(|name, instances| {
            let Some(room) = room(name) else {
                return;
            };
            instances.retain(|instance| instance.instant_on(timeproperty).is_some());
            instances.sort_by_key(|instance| Reverse(instance.instant_on(timeproperty)));
            instances.truncate(room);
            instances.sort_by_key(|instance| instance.instant_on(timeproperty));
        });
    }

    /// Keep, of every attribute stream (an attribute and the `datasetId` of its
    /// instances), only the most recent instances on `timeproperty` that
    /// `room` admits for the stream, in ascending order of it. An instance
    /// with no instant there is left out, as [`TemporalDocument::keep_last`]
    /// leaves it out. Scope history is valid over a span rather than at an
    /// instant (clause 4.18), so it is kept whole.
    pub fn keep_latest(&mut self, timeproperty: TimeProp, room: impl Fn(&AttributeName, Option<&Identifier>) -> usize) {
        self.reshape_instances(|name, instances| {
            if is_scope(name) {
                return;
            }
            instances.retain(|instance| instance.instant_on(timeproperty).is_some());
            instances.sort_by_key(|instance| Reverse(instance.instant_on(timeproperty)));
            let kept: Vec<bool> = {
                let mut taken: Vec<(Option<&Identifier>, usize, usize)> = Vec::new();
                instances
                    .iter()
                    .map(|instance| {
                        let dataset = instance.dataset_id();
                        match taken.iter_mut().find(|(held, _, _)| *held == dataset) {
                            Some((_, room, count)) if *count < *room => {
                                *count += 1;
                                true
                            }
                            Some(_) => false,
                            None => {
                                let room = room(name, dataset);
                                taken.push((dataset, room, usize::from(room > 0)));
                                room > 0
                            }
                        }
                    })
                    .collect()
            };
            let mut kept = kept.into_iter();
            instances.retain(|_| kept.next().unwrap_or(false));
            instances.sort_by_key(|instance| instance.instant_on(timeproperty));
        });
    }
}

/// Whether `name` is the reified Scope (clause 4.18).
fn is_scope(name: &AttributeName) -> bool {
    name.as_str() == expanded_properties::SCOPE.as_str()
}

/// `last_n` as a number of instances held in memory.
fn instance_count(last_n: NonZeroU32) -> usize {
    usize::try_from(last_n.get()).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_system_times::EntitySystemTimes,
        temporal::temporal_document::{TemporalDocument, last_instances::KeptInstances},
    };
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        identifier::Identifier,
        time::date_time::NgsiLdDateTime,
        time_prop::TimeProp,
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties;
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    const SPEED: &str = "https://example.com/speed";
    const BRAND: &str = "https://example.com/brand";
    const DATASET: &str = "urn:ngsi-ld:Dataset:a";

    fn name(raw: &str) -> AttributeName {
        raw.parse().expect("a valid attribute name")
    }

    /// An instance observed on day `day` of January when given, in `dataset`.
    fn instance(day: Option<u32>, dataset: Option<&str>) -> InstanceDocument {
        let observed = day.map(|day| format!("2024-01-{day:02}T00:00:00Z").parse::<NgsiLdDateTime>().expect("an instant"));
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .observed_at(observed.map(Slot::Set))
            .dataset_id(dataset.map(|raw| raw.parse::<Identifier>().expect("an identifier")))
            .build()
    }

    /// Vehicle 1 holding the instances of each attribute given.
    fn vehicle(attributes: impl IntoIterator<Item = (&'static str, Vec<InstanceDocument>)>) -> TemporalDocument {
        let attributes: IndexMap<AttributeName, AttributeMember> = attributes
            .into_iter()
            .map(|(raw, instances)| (name(raw), AttributeMember::Instances(instances)))
            .collect();
        let vehicle = "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier");
        let types = vec!["https://example.com/Vehicle".parse().expect("a type")];
        TemporalDocument::new(
            EntityDocument::new(Some(vehicle), types, None, None, attributes),
            EntitySystemTimes::default(),
            IndexMap::new(),
        )
    }

    /// What `document` holds of the attribute `raw`.
    fn held(document: &TemporalDocument, raw: &str) -> Vec<InstanceDocument> {
        let held = document.instances().filter(|(held, _)| held.as_str() == raw);
        held.map(|(_, instance)| instance.clone()).collect()
    }

    fn last(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).expect("a positive lastN")
    }

    /// Table 5.2.21-1 counts "per Attribute, per Entity": read page after page
    /// from the most recent instance on, an evolution keeps what it keeps read
    /// whole, whatever the datasets and wherever the pages meet.
    #[test]
    fn an_evolution_read_page_after_page_keeps_what_it_keeps_whole() {
        let speeds = |days: &[u32]| -> Vec<InstanceDocument> { days.iter().map(|day| instance(Some(*day), (day % 2 == 0).then_some(DATASET))).collect() };
        let brands = |days: &[u32]| -> Vec<InstanceDocument> { days.iter().map(|day| instance(Some(*day), None)).collect() };
        for n in 1..=8 {
            let mut whole = vehicle([(SPEED, speeds(&[1, 2, 3, 4, 5, 6, 7])), (BRAND, brands(&[2, 6]))]);
            whole.keep_last(TimeProp::Observed, last(n));
            let mut kept = KeptInstances::default();
            let mut read = (Vec::new(), Vec::new());
            for page in [(&[5, 6, 7][..], &[6][..]), (&[3, 4], &[]), (&[1, 2], &[2])] {
                let mut page = vehicle([(SPEED, speeds(page.0)), (BRAND, brands(page.1))]);
                page.keep_last_after(&mut kept, TimeProp::Observed, last(n));
                read.0.splice(0..0, held(&page, SPEED));
                read.1.splice(0..0, held(&page, BRAND));
            }
            assert_eq!(read, (held(&whole, SPEED), held(&whole, BRAND)), "lastN={n}");
        }
    }

    /// Clause 4.18 makes a Scope valid over a span, so no page counts or cuts
    /// its history.
    #[test]
    fn the_pages_of_an_evolution_keep_its_scope_whole() {
        let mut kept = KeptInstances::default();
        for _ in 0..2 {
            let mut page = vehicle([(properties::SCOPE.as_str(), vec![instance(Some(1), None), instance(None, None)])]);
            page.keep_last_after(&mut kept, TimeProp::Observed, last(1));
            assert_eq!(page.instance_count(), 2);
        }
        assert_eq!(kept, KeptInstances::default());
    }

    /// An instance with no instant on the Temporal Property has no place among
    /// the last ones, and an attribute left without any stays by its family.
    #[test]
    fn an_attribute_without_a_last_instance_stays_with_its_family() {
        let mut unobserved = vehicle([(SPEED, vec![instance(None, None)])]);
        unobserved.keep_last(TimeProp::Observed, last(3));
        assert_eq!(unobserved.instance_count(), 0);
        assert_eq!(unobserved.emptied().get(&name(SPEED)), Some(&AttributeType::Property));
    }
}
