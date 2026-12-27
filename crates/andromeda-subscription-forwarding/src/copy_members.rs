//! The members of a Subscription a context source may hold in its reduced copy.
//!
//! An update of a copy is a Fragment (clause 5.8.2.4), so a member that a
//! change of the subscription takes from its copy stays at the source until the
//! Fragment names it as deleted (clause 5.5.8). The copy's record therefore
//! names the members its source may hold: those of the last body it took, and
//! those of every one sent to it since. An update deletes each of them the
//! subscription does not give, however many earlier updates were missed, and no
//! other.

use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
use enumset::{EnumSet, EnumSetType};
use strum::{Display, EnumString};

/// A member of a Subscription that a reduced copy can carry and an update can
/// delete, stored under the name Table 5.2.12-1 gives it.
#[derive(Debug, Display, EnumSetType, EnumString)]
#[strum(serialize_all = "camelCase")]
pub enum CopyMember {
    /// `subscriptionName`.
    SubscriptionName,
    /// `description`.
    Description,
    /// `entities`.
    Entities,
    /// `watchedAttributes`.
    WatchedAttributes,
    /// `notificationTrigger`.
    NotificationTrigger,
    /// `timeInterval`.
    TimeInterval,
    /// `q`.
    Q,
    /// `geoQ`.
    GeoQ,
    /// `scopeQ`.
    ScopeQ,
    /// `jsonKeys`.
    JsonKeys,
    /// `csf`.
    Csf,
    /// `datasetId`.
    DatasetId,
    /// `throttling`.
    Throttling,
    /// `expiresAt`.
    ExpiresAt,
    /// `localOnly`.
    LocalOnly,
}

/// The members a request names, by what it does to each.
struct NamedMembers {
    /// Those it gives a value.
    given: EnumSet<CopyMember>,
    /// Those it deletes.
    deleted: EnumSet<CopyMember>,
}

/// The members a copy can carry that `request` names.
fn named_members(request: &SubscriptionRequest) -> NamedMembers {
    let mut named = NamedMembers {
        given: EnumSet::empty(),
        deleted: EnumSet::empty(),
    };
    /// Name each member by the field of the request that holds it.
    macro_rules! name {
        ($($member:ident: $field:ident),+ $(,)?) => {
            $(
                if request.$field.is_ngsi_ld_null() {
                    named.deleted.insert(CopyMember::$member);
                } else if request.$field.as_set().is_some() {
                    named.given.insert(CopyMember::$member);
                }
            )+
        };
    }
    name!(
        SubscriptionName: subscription_name,
        Description: description,
        Entities: entities,
        WatchedAttributes: watched_attributes,
        NotificationTrigger: notification_trigger,
        TimeInterval: time_interval,
        Q: q,
        GeoQ: geo_q,
        ScopeQ: scope_q,
        JsonKeys: json_keys,
        Csf: csf,
        DatasetId: dataset_id,
        Throttling: throttling,
        ExpiresAt: expires_at,
        LocalOnly: local_only,
    );
    named
}

/// The members `request` gives a value.
pub(crate) fn given_members(request: &SubscriptionRequest) -> EnumSet<CopyMember> {
    named_members(request).given
}

/// The members a copy that held `held` holds once its source took `fragment`.
pub(crate) fn members_after(held: EnumSet<CopyMember>, fragment: &SubscriptionRequest) -> EnumSet<CopyMember> {
    let NamedMembers { given, deleted } = named_members(fragment);
    (held - deleted) | given
}

#[cfg(test)]
mod tests {
    use crate::copy_members::{CopyMember, given_members, members_after};
    use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
    use enumset::EnumSet;
    use sonic_rs::json;

    /// A stored member reads back as the one it was written from, under the name
    /// the specification gives it.
    #[test]
    fn every_member_reads_back_from_the_name_it_is_stored_under() {
        let names: Vec<String> = EnumSet::<CopyMember>::all().iter().map(|member| member.to_string()).collect();
        pretty_assertions::assert_eq!(
            names,
            [
                "subscriptionName",
                "description",
                "entities",
                "watchedAttributes",
                "notificationTrigger",
                "timeInterval",
                "q",
                "geoQ",
                "scopeQ",
                "jsonKeys",
                "csf",
                "datasetId",
                "throttling",
                "expiresAt",
                "localOnly"
            ]
        );
        let read: EnumSet<CopyMember> = names.iter().filter_map(|name| name.parse::<CopyMember>().ok()).collect();
        pretty_assertions::assert_eq!(read, EnumSet::all());
    }

    /// Clause 5.5.8: a Fragment sets what it names, deletes what it names as
    /// the NGSI-LD Null and leaves every other member as it is.
    #[test]
    fn a_source_holds_what_a_fragment_set_and_what_it_left_alone() {
        let fragment: SubscriptionRequest =
            sonic_rs::from_value(&json!({"q": "speed>1", "expiresAt": "urn:ngsi-ld:null", "watchedAttributes": ["urn:ngsi-ld:null"]})).expect("a fragment");
        pretty_assertions::assert_eq!(given_members(&fragment), EnumSet::only(CopyMember::Q));
        pretty_assertions::assert_eq!(
            members_after(CopyMember::ExpiresAt | CopyMember::WatchedAttributes | CopyMember::Csf, &fragment),
            CopyMember::Q | CopyMember::Csf
        );
    }
}
