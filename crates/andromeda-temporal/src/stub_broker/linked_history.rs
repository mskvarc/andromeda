//! The history the stubbed broker reads for one entity: the page a test gave
//! it, or one observation beside one Relationship instance per entity it
//! links to.

use crate::stub_broker::{StubBroker, uri};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    time::date_time::NgsiLdDateTime,
};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
use andromeda_ngsi_ld_number::JsonNumber;
use std::iter;

impl StubBroker {
    /// The history rows one entity's links render into.
    ///
    /// Every known entity also carries one plain observation, so that a leaf
    /// with no outgoing link still has history in the window: an entity with an
    /// empty history is legitimately dropped from a join, and the traversal
    /// tests are about which entities are *reached*, not about that rule.
    pub(crate) fn rows(&self, entity_id: &Identifier) -> Vec<TemporalHistoryRow> {
        if let Some(page) = self.pages.get(entity_id) {
            return page.clone();
        }
        let instant = "2024-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("valid instant").get();
        let Some(targets) = self.links.get(entity_id) else {
            return Vec::new();
        };
        let reading = TemporalHistoryRow {
            attribute_name: "https://example.com/reading".parse::<AttributeName>().expect("valid attribute IRI"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Number {
                number: JsonNumber::try_from(1.0).expect("a finite number"),
                datatype: None,
            },
            observed_at: Some(instant),
            recorded_at: instant,
            created_at: Some(instant),
            modified_at: Some(instant),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{entity_id}:reading")))),
            metadata: None,
            stream_extent: StreamExtent::Whole,
        };
        iter::once(reading)
            .chain(targets.iter().map(|target| TemporalHistoryRow {
                attribute_name: "https://example.com/linksTo".parse::<AttributeName>().expect("valid attribute IRI"),
                attribute_type: AttributeType::Relationship,
                dataset_id: None,
                value: TemporalValue::Uri(target.as_uri().clone()),
                observed_at: Some(instant),
                recorded_at: instant,
                created_at: Some(instant),
                modified_at: Some(instant),
                instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{entity_id}:{target}")))),
                metadata: None,
                stream_extent: StreamExtent::Whole,
            }))
            .collect()
    }
}
