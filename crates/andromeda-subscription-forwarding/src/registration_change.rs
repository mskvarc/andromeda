//! Which updates of a registration the copies at its context source follow.
//!
//! Clause 5.8.1.4 has a copy updated when its registration is, and lets a broker
//! "only forward the update, if there was a relevant change". A copy is reduced
//! to what the registration covers and sent as it says the source is reached,
//! and whether the source is to hold one at all is decided on those members and
//! on the registration's Context Source Properties, which a `csf` reads. A new
//! `expiresAt`, which many sources renew periodically, changes none of it.
//!
//! An update that names another endpoint or tenant leaves the copies at a source
//! the registration no longer names. An update of a copy would reach the new
//! source, which holds none, so each is withdrawn from the source it is at and
//! another one placed.

use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;

/// Whether an update of a registration changes what the copies at its source
/// are written from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyRelevance {
    /// It does, so every copy there owes an update.
    Relevant,
    /// It names another source, so every copy is left at the one before.
    Moved,
    /// It does not.
    Irrelevant,
}

impl CopyRelevance {
    /// The relevance of the update that turned `before` into `after`.
    #[must_use]
    pub fn of_update(before: &ContextSourceRegistration, after: &ContextSourceRegistration) -> CopyRelevance {
        let ContextSourceRegistration {
            id: _,
            type_: _,
            registration_name: _,
            description: _,
            tenant,
            coverage,
            access,
            health: _,
            lifecycle: _,
            additional_properties,
        } = before;
        if *tenant != after.tenant || access.endpoint != after.access.endpoint {
            CopyRelevance::Moved
        } else if *coverage == after.coverage && *access == after.access && *additional_properties == after.additional_properties {
            CopyRelevance::Irrelevant
        } else {
            CopyRelevance::Relevant
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::registration_change::CopyRelevance;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};

    /// A registration holding the members of `members`, an object, over the
    /// defaults.
    fn registration(members: &Value) -> ContextSourceRegistration {
        let mut document = json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:b",
            "type": "ContextSourceRegistration",
            "endpoint": "http://broker-b:1056",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(members)) = (document.as_object_mut(), members.as_object()) {
            for (key, value) in members {
                target.insert(key, value.clone());
            }
        }
        sonic_rs::from_value(&document).expect("a valid registration")
    }

    #[test]
    fn a_renewal_or_a_new_name_is_nothing_a_copy_follows() {
        let renewed = registration(&json!({
            "expiresAt": "2030-01-01T00:00:00Z",
            "modifiedAt": "2025-01-01T00:00:00Z",
            "registrationName": "renamed",
            "description": "renewed",
            "timesSent": 7
        }));
        pretty_assertions::assert_eq!(CopyRelevance::of_update(&registration(&json!({})), &renewed), CopyRelevance::Irrelevant);
    }

    /// Clause 4.14: each tenant is a source of its own.
    #[test]
    fn another_endpoint_or_tenant_leaves_the_copies_at_the_source_before() {
        for change in [
            json!({"endpoint": "http://broker-c:1056"}),
            json!({"tenant": "city"}),
            json!({"endpoint": "http://broker-c:1056", "mode": "auxiliary"}),
        ] {
            pretty_assertions::assert_eq!(
                CopyRelevance::of_update(&registration(&json!({})), &registration(&change)),
                CopyRelevance::Moved,
                "{change}"
            );
        }
    }

    #[test]
    fn every_member_a_copy_is_written_from_or_chosen_by_is_followed() {
        for change in [
            json!({"information": [{"entities": [{"type": "https://example.org/Bus"}]}]}),
            json!({"mode": "auxiliary"}),
            json!({"operations": ["createSubscription"]}),
            json!({"datasetId": ["urn:ngsi-ld:Dataset:a"]}),
            json!({"contextSourceInfo": [{"key": "ngsildConformance", "value": "1.5"}]}),
            json!({"contextSourceAlias": "broker-b"}),
            json!({"https://example.org/tier": {"type": "Property", "value": "gold"}}),
        ] {
            pretty_assertions::assert_eq!(
                CopyRelevance::of_update(&registration(&json!({})), &registration(&change)),
                CopyRelevance::Relevant,
                "{change}"
            );
        }
    }
}
