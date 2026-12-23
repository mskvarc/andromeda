//! The filters a copy carries to its context source, and so which broker
//! decides the filters of the local subscription.
//!
//! Clause 5.8.1.4 removes `q`, `geoQ` and `scopeQ` from the copy once entities
//! may be split, and leaves them on it otherwise. A source conforms to the
//! version its registration declares (clause 4.3.6.6), and one that knows no
//! Scope, no `jsonKeys` or no path into a linked entity cannot decide a filter
//! written with it: it would refuse the copy, or ignore the member and notify
//! every entity. Such a filter is left off the copy, and this broker decides
//! the filters on what the source notifies.

use crate::{copy_members::CopyMember, reduced_copy::FilterCarriage};
use andromeda_federation::{error::FederationError, subscription::reads_filter_feature};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription};
use andromeda_ngsi_ld_query::filter::Filter;
use andromeda_ngsi_ld_render::version::filter_feature::FilterFeature;
use enumset::EnumSet;

/// Which broker decides the `q`, `geoQ` and `scopeQ` of a local subscription on
/// the entities one copy of it notifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterDecider {
    /// The source that holds the copy, which carries every filter.
    Source,
    /// This broker, since the source lacks a filter of the subscription.
    ThisBroker,
}

/// The filters the copy of one local subscription carries to one source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CarriedFilters {
    /// The filter members the copy is given.
    carried: EnumSet<CopyMember>,
    /// The filter members the subscription holds.
    held: EnumSet<CopyMember>,
}

/// The filter members `subscription` holds.
fn held_filters(subscription: &Subscription) -> EnumSet<CopyMember> {
    let filters = &subscription.filters;
    [
        (CopyMember::Q, filters.q.is_some()),
        (CopyMember::GeoQ, filters.geo_q.is_some()),
        (CopyMember::ScopeQ, filters.scope_q.is_some()),
        (CopyMember::JsonKeys, filters.json_keys.is_some()),
    ]
    .into_iter()
    .filter_map(|(member, held)| held.then_some(member))
    .collect()
}

/// The members of `held` that the source of `registration` cannot read as
/// `subscription` writes them. A `q` whose `jsonKeys` the source does not know
/// reads another value than the one the subscription means, so the two are
/// unreadable together.
///
/// # Errors
///
/// As [`reads_filter_feature`].
fn unreadable_filters(
    registration: &ContextSourceRegistration,
    subscription: &Subscription,
    held: EnumSet<CopyMember>,
) -> Result<EnumSet<CopyMember>, FederationError> {
    let mut unreadable = EnumSet::empty();
    if held.contains(CopyMember::ScopeQ) && !reads_filter_feature(registration, FilterFeature::ScopeQuery)? {
        unreadable |= CopyMember::ScopeQ;
    }
    if held.contains(CopyMember::JsonKeys) && !reads_filter_feature(registration, FilterFeature::JsonKeys)? {
        unreadable |= CopyMember::JsonKeys | CopyMember::Q;
    }
    let crosses = subscription.filters.q.as_ref().is_some_and(Filter::contains_linked_hop);
    if crosses && !reads_filter_feature(registration, FilterFeature::LinkedEntityPath)? {
        unreadable |= CopyMember::JsonKeys | CopyMember::Q;
    }
    Ok(unreadable)
}

impl CarriedFilters {
    /// The filters the copy of `subscription` carries to the source of
    /// `registration` under `carriage`.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when the registration's admitted
    /// `contextSourceInfo` does not read as admitted.
    pub fn at(registration: &ContextSourceRegistration, subscription: &Subscription, carriage: FilterCarriage) -> Result<CarriedFilters, FederationError> {
        let held = held_filters(subscription);
        let carried = match carriage {
            FilterCarriage::Strip => EnumSet::empty(),
            FilterCarriage::Keep => held - unreadable_filters(registration, subscription, held)?,
        };
        Ok(CarriedFilters { carried, held })
    }

    /// Whether the copy is given the filter `member`.
    pub(crate) fn carries(self, member: CopyMember) -> bool {
        self.carried.contains(member)
    }

    /// Which broker decides the filters of the subscription.
    pub(crate) fn decider(self) -> FilterDecider {
        if self.carried == self.held {
            FilterDecider::Source
        } else {
            FilterDecider::ThisBroker
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        carried_filters::{CarriedFilters, FilterDecider},
        copy_members::CopyMember,
        reduced_copy::FilterCarriage,
    };
    use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription};
    use enumset::EnumSet;
    use sonic_rs::{Value, json};

    /// A registration whose source conforms to `version`, when it names one.
    fn conforming_to(version: Option<&str>) -> ContextSourceRegistration {
        let mut registration = json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:older",
            "type": "ContextSourceRegistration",
            "endpoint": "http://broker-b:1056",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let Some(version) = version {
            registration["contextSourceInfo"] = json!([{"key": "ngsildConformance", "value": version}]);
        }
        sonic_rs::from_value(&registration).expect("a valid registration")
    }

    /// A subscription holding `filters`.
    fn filtering(filters: &[(&str, Value)]) -> Subscription {
        let mut subscription = json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Vehicle"}],
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        for (name, value) in filters {
            subscription[*name] = value.clone();
        }
        sonic_rs::from_value(&subscription).expect("a stored subscription")
    }

    /// The filters the copy carries, and which broker decides.
    fn carried(filters: &[(&str, Value)], version: Option<&str>, carriage: FilterCarriage) -> (EnumSet<CopyMember>, FilterDecider) {
        let filters = CarriedFilters::at(&conforming_to(version), &filtering(filters), carriage).expect("a readable registration");
        (filters.carried, filters.decider())
    }

    /// Table 4.3.6.8-1 gives an Entity its `scope` from 1.4 and a `JsonProperty`
    /// from 1.8, and clause 4.9 reads a path into a linked entity from 1.8, so a
    /// filter written with one is decided here for a source of an earlier
    /// version, and the source is not sent what it cannot read.
    #[test]
    fn a_filter_the_version_of_the_source_does_not_know_is_left_off_the_copy() {
        let speed = json!(r#""https://example.org/speed">10"#);
        let hop = json!(r#""https://example.org/owner"{"https://example.org/age"}>10"#);
        let scoped = [("q", speed.clone()), ("scopeQ", json!("/fleet"))];
        for (version, members, decider) in [
            (Some("1.3"), EnumSet::only(CopyMember::Q), FilterDecider::ThisBroker),
            (Some("1.4"), CopyMember::Q | CopyMember::ScopeQ, FilterDecider::Source),
            (None, CopyMember::Q | CopyMember::ScopeQ, FilterDecider::Source),
        ] {
            pretty_assertions::assert_eq!(carried(&scoped, version, FilterCarriage::Keep), (members, decider), "{version:?}");
        }
        for (version, members, decider) in [
            (Some("1.6"), EnumSet::empty(), FilterDecider::ThisBroker),
            (Some("1.8"), EnumSet::only(CopyMember::Q), FilterDecider::Source),
        ] {
            pretty_assertions::assert_eq!(carried(&[("q", hop.clone())], version, FilterCarriage::Keep), (members, decider), "{version:?}");
        }
        let keyed = [("q", speed), ("jsonKeys", json!("https://example.org/speed"))];
        pretty_assertions::assert_eq!(
            carried(&keyed, Some("1.6"), FilterCarriage::Keep),
            (EnumSet::empty(), FilterDecider::ThisBroker)
        );
    }

    /// Clause 5.8.1.4: no filter travels once entities may be split. A
    /// subscription holding none leaves nothing to decide.
    #[test]
    fn split_entities_leave_every_filter_to_this_broker() {
        let scoped = [("scopeQ", json!("/fleet"))];
        pretty_assertions::assert_eq!(carried(&scoped, None, FilterCarriage::Strip), (EnumSet::empty(), FilterDecider::ThisBroker));
        pretty_assertions::assert_eq!(carried(&[], Some("1.0"), FilterCarriage::Keep), (EnumSet::empty(), FilterDecider::Source));
    }
}
