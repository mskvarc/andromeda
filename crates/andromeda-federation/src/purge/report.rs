//! The entities the failure of a forwarded purge is reported against.
//!
//! Table 5.2.17-1 has the `entityId` of an error be the entity it is about, so a purge a
//! source failed is reported against the entities it asked for there, as far as this
//! broker knows any: the ones it selected itself, and the ones the registration names.
//! The registration stands for the entities nobody here knows. An entity is asked for by
//! its type as well as its identifier (clause 5.12), so an error never names one of
//! another type.

use crate::{FederationService, expanded_constraints::ExpandedConstraints};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    registration::ContextSourceRegistration,
    registration_matching::{entity_specification::EntitySpecification, match_specification::RegistrationMatchSpecification},
};
use std::slice;

/// An entity a purge selected on this broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedEntity {
    /// Its identifier.
    pub id: Identifier,
    /// The expanded names of the types it carries.
    pub types: Vec<EntityTypeName>,
}

/// Those of `selected` that `csr` covers.
pub(crate) fn covered_entities<'e>(csr: &ContextSourceRegistration, selected: &'e [SelectedEntity]) -> Vec<&'e SelectedEntity> {
    let is_covered = |SelectedEntity { id, types }: &SelectedEntity| {
        let entity = EntitySpecification::of_entity(types, id);
        RegistrationMatchSpecification::<AttributeName> {
            entities: slice::from_ref(&entity),
            attributes: &[],
        }
        .covers(csr)
    };
    selected.iter().filter(|entity| is_covered(entity)).collect()
}

/// The identifiers a failure to purge anything of `csr` is reported against: those of
/// `covered`, the entities selected here that it covers, else the ones its information
/// names among those `asked` for, else its own.
pub(crate) fn reported_ids(csr: &ContextSourceRegistration, covered: &[&SelectedEntity], asked: &ExpandedConstraints) -> Vec<Identifier> {
    // clone: the report outlives the registration and the entities it is made of
    if !covered.is_empty() {
        return covered.iter().map(|entity| entity.id.clone()).collect();
    }
    let entries = csr.coverage.information.iter().flat_map(|information| information.entities.iter().flatten());
    let declared: Vec<Identifier> = entries
        .filter_map(|entry| entry.id.as_ref().filter(|id| asked.admit(id, entry.type_.names())))
        .cloned()
        .collect();
    if declared.is_empty() { vec![csr.id.clone()] } else { declared }
}

impl FederationService {
    /// The entities `ids` names on this broker with the types they carry, for a purge to
    /// be forwarded once it has deleted them here, after which nothing tells their types.
    ///
    /// None where the purge reaches no context source. An entity whose types can't be
    /// read is left out, since no failure can be said to be about it.
    pub async fn selected_entities(&self, target: &ContextTarget, ids: &[Identifier]) -> Vec<SelectedEntity> {
        if ids.is_empty() || !target.permits_federation() || !self.holds_registrations() {
            return Vec::new();
        }
        let mut types = self.local_entity_types.types_of_entities(target, ids).await;
        let known = ids.iter().filter_map(|id| types.remove_entry(id));
        known.map(|(id, types)| SelectedEntity { id, types }).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        expanded_constraints::ExpandedConstraints,
        fixed_registration_store::{offline_service, service_holding_entity_of},
        purge::report::{SelectedEntity, covered_entities, reported_ids},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use andromeda_ngsi_ld_query::entity_constraint::EntityConstraint;
    use sonic_rs::{Value, json};

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("valid URI")
    }

    /// The entity `id` of the type `https://example.org/<entity_type>`.
    fn entity(id: &str, entity_type: &str) -> SelectedEntity {
        SelectedEntity {
            id: uri(id),
            types: vec![format!("https://example.org/{entity_type}").parse().expect("a valid type name")],
        }
    }

    fn registration(entities: &Value) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": "redirect",
            "information": [{"entities": entities}],
            "operations": ["purgeEntity"],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// What a request for `types`, full IRIs, asks for.
    async fn asking_for(types: &str) -> ExpandedConstraints {
        let service = offline_service(Vec::new());
        let prepared = service.engine().prepare_term_context(&ContextSpec::none());
        let selector = EntityConstraint {
            type_selection: Some(types.parse().expect("a valid type selection")),
            ..EntityConstraint::default()
        };
        ExpandedConstraints::expand(service.engine(), &prepared, &[selector])
            .await
            .expect("the selector expands")
    }

    /// Table 5.2.17-1 and clause 5.12: a failure is about the entities of a registered
    /// type under a registered identifier, then about the ones the registration names, and
    /// about the registration where neither is known.
    #[tokio::test]
    async fn a_failure_is_reported_against_the_covered_entities_then_the_declared_ones_then_the_registration() {
        let vehicles = [entity("urn:v:1", "Vehicle"), entity("urn:v:2", "Vehicle")];
        let mixed = [entity("urn:v:1", "Vehicle"), entity("urn:t:1", "Tram")];
        let named = json!([{"id": "urn:v:1", "type": "https://example.org/Vehicle"}]);
        let of_vehicles = json!([{"type": "https://example.org/Vehicle"}]);
        let of_trams = json!([{"type": "https://example.org/Tram"}, {"id": "urn:v:9", "type": "https://example.org/Vehicle"}]);
        for (entities, selected, asked, expected) in [
            (&named, &vehicles[..], "https://example.org/Vehicle", vec!["urn:v:1"]),
            (&named, &[], "https://example.org/Vehicle", vec!["urn:v:1"]),
            (&of_vehicles, &[], "https://example.org/Vehicle", vec!["urn:ngsi-ld:csr:1"]),
            (&of_vehicles, &vehicles, "https://example.org/Vehicle", vec!["urn:v:1", "urn:v:2"]),
            (&of_vehicles, &mixed, "https://example.org/Vehicle,https://example.org/Tram", vec!["urn:v:1"]),
            (&of_trams, &vehicles, "https://example.org/Tram", vec!["urn:ngsi-ld:csr:1"]),
        ] {
            let csr = registration(entities);
            let reported = reported_ids(&csr, &covered_entities(&csr, selected), &asking_for(asked).await);
            pretty_assertions::assert_eq!(reported.iter().map(Identifier::as_str).collect::<Vec<_>>(), expected, "{entities} {asked}");
        }
    }

    /// The types are read only where a registration can make use of them.
    #[tokio::test]
    async fn the_types_of_the_selected_entities_are_read_where_the_purge_is_forwarded() {
        let vehicle = || vec!["https://example.org/Vehicle".parse().expect("a valid type name")];
        let ids = [uri("urn:v:1"), uri("urn:v:2")];
        let forwarding = service_holding_entity_of(vec![registration(&json!([{"type": "https://example.org/Vehicle"}]))], vehicle());
        let selected = forwarding.selected_entities(&ContextTarget::Live, &ids).await;
        pretty_assertions::assert_eq!(selected, [entity("urn:v:1", "Vehicle"), entity("urn:v:2", "Vehicle")]);
        let alone = service_holding_entity_of(Vec::new(), vehicle());
        pretty_assertions::assert_eq!(alone.selected_entities(&ContextTarget::Live, &ids).await, Vec::new());
    }
}
