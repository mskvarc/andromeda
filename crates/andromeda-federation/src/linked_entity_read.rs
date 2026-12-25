//! Which context sources a Linked Entity is read from, and by which operation
//! (clauses 4.5.23 and 4.20).
//!
//! No clause names the operation a broker reads a Linked Entity by. Many can be
//! asked for in one query, so a source that takes one is sent one, by whichever
//! binding it advertises. One that advertises the retrieval of an Entity alone
//! (Table 4.20-1 `retrieveEntity`) holds its part all the same, and is asked for one
//! Entity at a time. The rule is one for a `q` that crosses a Relationship and for a
//! join of split Entities, so that an answer shows the Entities it was selected by.
//!
//! A join of whole Entities asks for each on its own, since its holder resolves what it
//! links to for the levels that are left. So it retrieves the Entity wherever it can, and
//! sends a query for the one where a registration offers a query alone, unless a
//! retrieval brings the whole Entity from the same source.
//!
//! Several registrations can lead to one source. A retrieval is handed all of them
//! together, so that a source that can't tell their requests apart is sent one.

use crate::{
    FederationService,
    error::FederationError,
    matched_registrations::MatchedRegistrations,
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedEntities},
    query_forwarding_error::QueryForwardingError,
    read_binding::{ReadIntent, read_binding_for},
    registration_selection::RegistrationServing,
    request::{ForwardQueryRequest, ForwardRetrieveRequest},
    silent_registrations::SilentRegistrations,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, registration_matching::entity_specification::EntitySpecification};
use indexmap::IndexMap;
use url::Url;

/// How the source of a registration is read for Linked Entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedEntityBinding {
    /// A query names many of them.
    Query,
    /// A retrieval names one.
    Retrieval,
}

impl LinkedEntityBinding {
    /// How the source of `registration` is read, `None` where it advertises neither a
    /// query nor the retrieval of an Entity.
    #[must_use]
    pub fn of(registration: &ContextSourceRegistration) -> Option<LinkedEntityBinding> {
        if read_binding_for(ReadIntent::Query, registration).is_some() {
            Some(LinkedEntityBinding::Query)
        } else if ForwardingOperation::RetrieveEntity.matches(registration) {
            Some(LinkedEntityBinding::Retrieval)
        } else {
            None
        }
    }
}

/// The registrations whose sources a join of whole Entities asks for one, by how each is
/// asked. A source is asked both ways only for what its retrieval does not bring.
#[derive(Debug, Default)]
pub struct WholeEntitySources {
    /// Those that offer the retrieval of an Entity.
    pub retrieved: Vec<ContextSourceRegistration>,
    /// Those that offer a query alone.
    pub queried: Vec<ContextSourceRegistration>,
}

impl WholeEntitySources {
    /// How the sources of `registrations`, which offer one or the other, are asked for the
    /// Entity `id`, declared to be of `types`.
    ///
    /// A retrieval brings the whole Entity by a registration that covers it by one of these
    /// types and names no Attributes and no `datasetId`, and its source is then not queried
    /// by another registration. One that names some is sent them (clause 4.3.6.1), and one
    /// for other types alone does not say that the source has the Entity.
    fn among(registrations: Vec<ContextSourceRegistration>, id: &Identifier, types: &[EntityTypeName]) -> WholeEntitySources {
        let (retrieved, mut queried): (Vec<_>, Vec<_>) = registrations
            .into_iter()
            .partition(|registration| ForwardingOperation::RetrieveEntity.matches(registration));
        let wanted = EntitySpecification::of_entity(types, id);
        let brings_whole = |registration: &&ContextSourceRegistration| {
            let mut blocks = registration.coverage.information.iter();
            registration.coverage.dataset_id.is_none() && blocks.any(|block| wanted.matches_entity_axis(block) && block.attribute_names().next().is_none())
        };
        let whole: Vec<&ContextSourceRegistration> = retrieved.iter().filter(brings_whole).collect();
        queried.retain(|registration| !whole.iter().any(|known| leads_to_the_source_of(known, registration)));
        WholeEntitySources { retrieved, queried }
    }
}

/// Whether two registrations lead to one source, which its endpoint names together with
/// the tenant it is asked as.
fn leads_to_the_source_of(registration: &ContextSourceRegistration, other: &ContextSourceRegistration) -> bool {
    registration.access.endpoint.url() == other.access.endpoint.url() && registration.tenant == other.tenant
}

/// Those of `registrations` that lead to each source, which its endpoint names.
pub fn by_source(registrations: Vec<ContextSourceRegistration>) -> impl Iterator<Item = Vec<ContextSourceRegistration>> {
    let mut sources: IndexMap<Url, Vec<ContextSourceRegistration>> = IndexMap::new();
    for registration in registrations {
        // clone: the source is known by its endpoint once its registrations are handed over
        sources.entry(registration.access.endpoint.url().clone()).or_default().push(registration);
    }
    sources.into_values()
}

impl FederationService {
    /// Read the registrations whose sources the Linked Entities of `request` are read
    /// from: as [`FederationService::match_query`], with those that advertise the
    /// retrieval of an Entity alone.
    ///
    /// # Errors
    ///
    /// As [`FederationService::match_query`].
    pub async fn match_linked_entities(&self, target: &ContextTarget, request: &ForwardQueryRequest<'_>) -> Result<MatchedRegistrations, QueryForwardingError> {
        self.matched_serving(target, request, RegistrationServing::LinkedEntity).await
    }

    /// Read the registrations whose sources a join of whole Entities asks for the one
    /// `request` names, declared to be of `types`, in the modes it contacts.
    ///
    /// # Errors
    ///
    /// As [`FederationService::match_retrieve`].
    pub async fn match_whole_entity(
        &self,
        target: &ContextTarget,
        request: &ForwardRetrieveRequest<'_>,
        types: &[EntityTypeName],
    ) -> Result<WholeEntitySources, FederationError> {
        let registrations = self.registrations_naming(target, request, RegistrationServing::LinkedEntity).await?;
        Ok(WholeEntitySources::among(registrations, request.entity_id, types))
    }

    /// Retrieve a Linked Entity from the sources of `registrations`, as
    /// [`FederationService::forward_retrieve`], for the reading `silent` belongs to.
    ///
    /// A registration that gives the reading no response is sent no other request of it,
    /// and what its source holds of the other Entities is not known. The results say so by
    /// a warning, and their
    /// [`passed_over`](crate::matched_sources::MatchedSources::passed_over) says for which of them
    /// another retrieval of the reading has reported it.
    ///
    /// # Errors
    ///
    /// As [`FederationService::forward_retrieve`].
    pub async fn forward_linked_retrieve(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        registrations: Vec<ContextSourceRegistration>,
        silent: &SilentRegistrations,
    ) -> Result<ForwardReadOutcome<ForwardedEntities>, FederationError> {
        self.retrieved_from(target, request, registrations, Some(silent)).await
    }
}

#[cfg(test)]
mod tests {
    use crate::linked_entity_read::{LinkedEntityBinding, WholeEntitySources};
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::{JsonValueMutTrait, json};

    /// The registration numbered `number` of the source at `host`, asked as `tenant`,
    /// which offers `operations`.
    fn registration(number: u8, host: &str, tenant: Option<&str>, operations: &[&str]) -> ContextSourceRegistration {
        let mut document = json!({
            "id": format!("urn:ngsi-ld:ContextSourceRegistration:{number}"),
            "type": "ContextSourceRegistration",
            "endpoint": format!("http://{host}:1056"),
            "information": [{"entities": [{"type": "https://example.org/Room"}]}],
            "operations": operations,
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let Some(tenant) = tenant {
            document.as_object_mut().expect("an object").insert("tenant", tenant);
        }
        sonic_rs::from_value(&document).expect("a valid registration")
    }

    /// How the sources of `registrations` are asked for Room 1, by the numbers of the
    /// registrations.
    fn asked(registrations: Vec<ContextSourceRegistration>) -> (Vec<String>, Vec<String>) {
        let numbers = |registrations: &[ContextSourceRegistration]| -> Vec<String> {
            let numbers = registrations
                .iter()
                .filter_map(|registration| registration.id.as_str().rsplit(':').next().map(str::to_owned));
            numbers.collect()
        };
        let room = "urn:ngsi-ld:Room:1".parse().expect("an identifier");
        let types = ["https://example.org/Room".parse().expect("a type")];
        let sources = WholeEntitySources::among(registrations, &room, &types);
        (numbers(&sources.retrieved), numbers(&sources.queried))
    }

    /// Clause 4.3.6.1 narrows a retrieval to what its registration names. Registration 1
    /// offers the retrieval of what `information` says, in the datasets of `datasets`, and
    /// registration 2 a query for Rooms at the same source.
    #[test]
    fn a_source_whose_retrieval_brings_a_part_is_queried_as_well() {
        let (room, hall) = (json!([{"type": "https://example.org/Room"}]), json!([{"type": "https://example.org/Hall"}]));
        for (information, datasets, queried) in [
            (json!([{"entities": room}]), None, &[][..]),
            (json!([{"entities": hall}, {"entities": room}]), None, &[]),
            (json!([{"entities": room, "propertyNames": ["https://example.org/capacity"]}]), None, &["2"]),
            (json!([{"entities": hall, "propertyNames": ["https://example.org/capacity"]}]), None, &["2"]),
            (json!([{"entities": hall}]), None, &["2"]),
            (json!([{"entities": room}]), Some(json!(["urn:ngsi-ld:Dataset:1"])), &["2"]),
        ] {
            let mut retrieving = registration(1, "broker-b", None, &["retrieveEntity"]);
            retrieving.coverage.information = sonic_rs::from_value(&information).expect("the blocks");
            retrieving.coverage.dataset_id = datasets.map(|datasets| sonic_rs::from_value(&datasets).expect("the datasets"));
            let both = vec![retrieving, registration(2, "broker-b", None, &["queryEntity"])];
            let expected = (vec!["1".to_owned()], queried.iter().map(|number| (*number).to_owned()).collect());
            pretty_assertions::assert_eq!(asked(both), expected, "{information}");
        }
    }

    /// Registrations 1 and 2 offer the retrieval. Registration 3 offers a query and leads
    /// to the source of registration 1, registration 4 to that source as another tenant,
    /// and registration 5 to a source of its own.
    #[test]
    fn a_source_is_asked_for_a_whole_entity_by_one_operation() {
        let sources = asked(vec![
            registration(1, "broker-b", None, &["retrieveEntity"]),
            registration(2, "broker-c", None, &["retrieveOps"]),
            registration(3, "broker-b", None, &["queryEntity"]),
            registration(4, "broker-b", Some("other"), &["queryEntity"]),
            registration(5, "broker-d", None, &["queryBatch"]),
        ]);
        pretty_assertions::assert_eq!(sources, (["1", "2"].map(str::to_owned).to_vec(), ["4", "5"].map(str::to_owned).to_vec()));
    }

    /// Table 4.20-2: `retrieveOps` holds both operations.
    #[test]
    fn a_source_is_queried_where_it_can_be_and_retrieved_from_otherwise() {
        for (operations, binding) in [
            (&["retrieveOps"][..], Some(LinkedEntityBinding::Query)),
            (&["retrieveEntity", "queryBatch"], Some(LinkedEntityBinding::Query)),
            (&["retrieveEntity"], Some(LinkedEntityBinding::Retrieval)),
            (&["createEntity"], None),
        ] {
            let registration = registration(1, "broker-b", None, operations);
            pretty_assertions::assert_eq!(LinkedEntityBinding::of(&registration), binding, "{operations:?}");
        }
    }
}
