//! Whether two holders of a Temporal Evolution answered one and the same
//! instance (clauses 4.5.6 and 4.5.7).
//!
//! An `instanceId` names an instance, so two instances carrying different ones
//! are two whatever they hold. Clause 4.5.7 has systems maintain it as a
//! "should", and a Scope has none (clause 4.5.6), so an instance answered
//! without one is told by what it holds: its `datasetId`, its value with
//! everything beside it, and the instant it stands at. The `createdAt` and
//! `modifiedAt` say when a holder recorded it, which differs from one holder to
//! the next, so they tell two instances apart only where nothing else dates
//! them.

use crate::document::{attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time::system_instant::SystemInstant, time_prop::TimeProp};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;

/// The instants that date an instance.
///
/// Instances of two moments are never one, so one is looked up by its moment
/// before any content is compared.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InstanceMoment {
    /// Its `observedAt`.
    observed_at: Option<DateTime<Utc>>,
    /// Its `deletedAt`.
    deleted_at: Option<DateTime<Utc>>,
    /// Its `createdAt` and `modifiedAt`, of an instance neither observed nor
    /// deleted.
    recorded: Option<(Option<SystemInstant>, Option<SystemInstant>)>,
}

impl InstanceMoment {
    /// The Temporal Properties that date an instance, the first it carries before
    /// the others.
    pub const DATING_ORDER: [TimeProp; 4] = [TimeProp::Observed, TimeProp::Deleted, TimeProp::Modified, TimeProp::Created];

    /// The moment of `instance`.
    #[must_use]
    pub fn of(instance: &InstanceDocument) -> InstanceMoment {
        let observed_at = instance.instant_on(TimeProp::Observed);
        let deleted_at = instance.instant_on(TimeProp::Deleted);
        InstanceMoment {
            observed_at,
            deleted_at,
            recorded: (observed_at.is_none() && deleted_at.is_none()).then_some((instance.created_at, instance.modified_at)),
        }
    }

    /// The first Temporal Property of [`Self::DATING_ORDER`] the instance
    /// carries, and its instant there; `None` when nothing dates it.
    ///
    /// Two instances of one moment have it in common, so a store finds the ones
    /// an instance may be by it alone.
    #[must_use]
    pub fn dated(&self) -> Option<(TimeProp, DateTime<Utc>)> {
        let (created_at, modified_at) = self.recorded.unwrap_or_default();
        Self::DATING_ORDER.into_iter().find_map(|property| {
            let instant = match property {
                TimeProp::Observed => self.observed_at,
                TimeProp::Deleted => self.deleted_at,
                TimeProp::Modified => modified_at.map(SystemInstant::get),
                TimeProp::Created => created_at.map(SystemInstant::get),
            };
            Some((property, instant?))
        })
    }
}

impl InstanceDocument {
    /// Whether `other`, an instance of the same attribute another holder
    /// answered, is this one: they don't carry an `instanceId` each, and they
    /// are of one moment and hold the same.
    #[must_use]
    pub fn is_restated_by(&self, other: &InstanceDocument) -> bool {
        let named_apart = self.instance_id.is_some() && other.instance_id.is_some();
        !named_apart && InstanceMoment::of(self) == InstanceMoment::of(other) && self.holds_the_same(other)
    }

    /// Whether `other` carries the same members, those a holder adds of its own
    /// aside: `instanceId`, `createdAt` and `modifiedAt`, in the sub-attributes
    /// too.
    fn holds_the_same(&self, other: &InstanceDocument) -> bool {
        let InstanceDocument {
            family: _,
            dataset_id,
            value,
            observed_at,
            expires_at,
            unit_code,
            value_type,
            object_types,
            created_at: _,
            modified_at: _,
            deleted_at,
            instance_id: _,
            proof_seals,
            sub_attributes,
        } = self;
        self.implied_family() == other.implied_family()
            && *dataset_id == other.dataset_id
            && *value == other.value
            && *observed_at == other.observed_at
            && *expires_at == other.expires_at
            && *unit_code == other.unit_code
            && *value_type == other.value_type
            && *object_types == other.object_types
            && *deleted_at == other.deleted_at
            && *proof_seals == other.proof_seals
            && hold_the_same(sub_attributes, &other.sub_attributes)
    }
}

/// Whether `left` and `right` name the same sub-attributes, each holding the
/// same instances in the same order.
fn hold_the_same(left: &IndexMap<AttributeName, AttributeMember>, right: &IndexMap<AttributeName, AttributeMember>) -> bool {
    left.len() == right.len()
        && left.iter().all(|(name, held)| match (held, right.get(name)) {
            (AttributeMember::Instances(held), Some(AttributeMember::Instances(other))) => {
                held.len() == other.len() && held.iter().zip(other).all(|(held, other)| held.holds_the_same(other))
            }
            (AttributeMember::Remove, Some(AttributeMember::Remove)) => true,
            (AttributeMember::Instances(_), Some(AttributeMember::Remove) | None) | (AttributeMember::Remove, Some(AttributeMember::Instances(_)) | None) => {
                false
            }
        })
}

#[cfg(test)]
mod tests {
    use crate::{
        document::{
            attribute_member::AttributeMember,
            instance_document::{InstanceDocument, InstanceDocumentParts, restatement::InstanceMoment},
            slot::Slot,
            written_value::{ValueSlot, WrittenValue},
        },
        expanded_value::ExpandedValue,
        literal::{Literal, LiteralValue},
    };
    use andromeda_ngsi_ld_lexicon::{
        attribute_type::AttributeType,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
        time_prop::TimeProp,
    };
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;

    fn text(value: &str) -> ValueSlot {
        ValueSlot::Set(WrittenValue::Value(vec![ExpandedValue::Literal(Literal::plain(LiteralValue::String(
            value.into(),
        )))]))
    }

    fn recorded(day: u32) -> SystemInstant {
        format!("2024-02-{day:02}T00:00:00Z").parse().expect("an instant")
    }

    /// `/a` observed on January 1, with a sub-attribute, as the holder that
    /// recorded both on `day` of February answers it.
    fn observed(day: u32) -> InstanceDocument {
        let source = InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(text("gate"))
            .created_at(Some(recorded(day)))
            .modified_at(Some(recorded(day)))
            .build();
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .value(text("/a"))
            .observed_at(Some(Slot::Set("2024-01-01T00:00:00Z".parse().expect("an instant"))))
            .created_at(Some(recorded(day)))
            .modified_at(Some(recorded(day)))
            .sub_attributes(IndexMap::from([(
                "https://example.org/source".parse().expect("a name"),
                AttributeMember::Instances(vec![source]),
            )]))
            .build()
    }

    /// `instance` with its members changed by `change`.
    fn changed(instance: InstanceDocument, change: impl FnOnce(&mut InstanceDocumentParts)) -> InstanceDocument {
        let mut parts = instance.into_parts();
        change(&mut parts);
        InstanceDocument::builder()
            .family(parts.family)
            .dataset_id(parts.dataset_id)
            .value(parts.value)
            .observed_at(parts.observed_at)
            .unit_code(parts.unit_code)
            .created_at(parts.created_at)
            .modified_at(parts.modified_at)
            .deleted_at(parts.deleted_at)
            .instance_id(parts.instance_id)
            .sub_attributes(parts.sub_attributes)
            .build()
    }

    fn named(instance: InstanceDocument, id: &str) -> InstanceDocument {
        changed(instance, |parts| parts.instance_id = Some(id.parse().expect("an identifier")))
    }

    #[test]
    fn an_instance_two_holders_recorded_is_one_unless_each_names_it() {
        for (held, answered, one) in [
            (observed(1), observed(2), true),
            (named(observed(1), "urn:i:1"), observed(2), true),
            (named(observed(1), "urn:i:1"), named(observed(1), "urn:i:2"), false),
        ] {
            assert_eq!(held.is_restated_by(&answered), one, "{held:?} beside {answered:?}");
            assert_eq!(answered.is_restated_by(&held), one, "{answered:?} beside {held:?}");
        }
    }

    #[test]
    fn instances_that_differ_in_what_they_hold_or_when_are_two() {
        let changes: [fn(&mut InstanceDocumentParts); 6] = [
            |parts| parts.value = text("/b"),
            |parts| parts.dataset_id = Some("urn:ngsi-ld:Dataset:a".parse().expect("an identifier")),
            |parts| parts.unit_code = Some(Slot::Set("CEL".parse().expect("a unit code"))),
            |parts| parts.observed_at = Some(Slot::Set("2024-01-02T00:00:00Z".parse().expect("an instant"))),
            |parts| parts.deleted_at = Some("2024-01-02T00:00:00Z".parse().expect("an instant")),
            |parts| parts.sub_attributes.clear(),
        ];
        for change in changes {
            let other = changed(observed(1), change);
            assert!(!observed(1).is_restated_by(&other), "{other:?}");
            assert!(!other.is_restated_by(&observed(1)), "{other:?}");
        }
    }

    /// Without an `observedAt` or a `deletedAt` the times the holders recorded
    /// are all that dates two instances.
    #[test]
    fn an_undated_instance_is_dated_by_the_times_it_was_recorded_at() {
        let undated = |day| changed(observed(day), |parts| parts.observed_at = None);
        assert!(undated(1).is_restated_by(&undated(1)));
        assert!(!undated(1).is_restated_by(&undated(2)));
        let deleted = |day| {
            changed(undated(day), |parts| {
                parts.deleted_at = Some("2024-01-02T00:00:00Z".parse().expect("an instant"));
            })
        };
        assert!(deleted(1).is_restated_by(&deleted(2)));
        assert_eq!(InstanceMoment::of(&deleted(1)), InstanceMoment::of(&deleted(2)));
    }

    #[test]
    fn an_instance_is_found_by_the_first_instant_it_carries() {
        let instant = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("an instant").get();
        let undated = |instance| changed(instance, |parts| parts.observed_at = None);
        let deleted = changed(undated(observed(1)), |parts| {
            parts.deleted_at = Some("2024-01-02T00:00:00Z".parse().expect("an instant"));
        });
        let created = changed(undated(observed(1)), |parts| parts.modified_at = None);
        let nameless = changed(undated(observed(1)), |parts| (parts.modified_at, parts.created_at) = (None, None));
        for (instance, dated) in [
            (observed(1), Some((TimeProp::Observed, instant("2024-01-01T00:00:00Z")))),
            (deleted, Some((TimeProp::Deleted, instant("2024-01-02T00:00:00Z")))),
            (undated(observed(1)), Some((TimeProp::Modified, instant("2024-02-01T00:00:00Z")))),
            (created, Some((TimeProp::Created, instant("2024-02-01T00:00:00Z")))),
            (nameless, None),
        ] {
            assert_eq!(InstanceMoment::of(&instance).dated(), dated, "{instance:?}");
        }
    }
}
