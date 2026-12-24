//! The steps a filter's `rel{…}` hops take out of an entity (clause 4.9).
//!
//! An in-memory evaluation of a hop reads the linked entities from a source
//! its caller fills beforehand. What that source has to hold follows from the
//! filter and the entity alone: each hop crosses the objects of one
//! Relationship, and continues along the rest of its chain in the entity each
//! object names. Listing those steps here keeps the gathering and the
//! evaluation on one reading of which objects a hop crosses.

use crate::{
    q::attribute_axis::{objects_among, relationship_instances},
    queried_entity::attribute_reading::{QueriedEntity, QueriedInstance},
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::{
    filter::{Filter, attribute_path::AttributePath, instance_metadata::InstanceMetadata},
    name_stage::Expanded,
};

/// One Relationship object a hop crosses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopStep<'a> {
    /// The object: the identifier of the linked entity.
    pub object: &'a str,
    /// The types the Relationship's `objectType` declares the linked entity
    /// of, none when it is annotated with none (clause 4.5.23.1).
    pub object_types: Vec<EntityTypeName>,
}

/// The Relationships each Query Term of an expression crosses, outermost
/// first, in pre-order; a term reading the entity itself crosses none and is
/// left out.
#[must_use]
pub fn hop_chains(expr: &Filter<Expanded>) -> Vec<Vec<&AttributeIri>> {
    match expr {
        Filter::And(terms) | Filter::Or(terms) => terms.iter().flat_map(hop_chains).collect(),
        Filter::Term(pred) => {
            let chain = relationships_of(pred.path());
            if chain.is_empty() { Vec::new() } else { vec![chain] }
        }
    }
}

/// The Relationships `path` crosses, outermost first.
fn relationships_of(path: &AttributePath<Expanded>) -> Vec<&AttributeIri> {
    let mut chain = Vec::new();
    let mut current = path;
    while let AttributePath::Linked { relationship, inner, .. } = current {
        chain.push(relationship);
        current = inner;
    }
    chain
}

/// Every step a hop across `relationship` takes out of `entity`: one per
/// object of the Relationship, the same objects the evaluator crosses.
pub fn hop_steps<'a, E: QueriedEntity<'a>>(entity: E, relationship: &AttributeIri) -> impl Iterator<Item = HopStep<'a>> {
    relationship_instances(entity, relationship).flat_map(|instance| {
        // A type that is no type name declares no entity a source can be asked
        // for by it.
        let object_types: Vec<EntityTypeName> = instance
            .metadata(InstanceMetadata::ObjectType)
            .filter_map(|declared| declared.parse().ok())
            .collect();
        objects_among(instance.values()).map(move |object| HopStep {
            object,
            object_types: object_types.clone(), // clone: every object of the instance is declared of the same types
        })
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        q::hop_steps::{hop_chains, hop_steps},
        queried_entity::expanded_fixture::FixtureEntity,
    };
    use andromeda_ngsi_ld_lexicon::attribute_iri::AttributeIri;
    use andromeda_ngsi_ld_query::{
        filter::Filter,
        name_stage::{Expanded, Written},
    };
    use sonic_rs::json;

    /// An entity whose `a` Relationship names X through one instance, annotated
    /// with a type, and Y through another, and whose `p` Property spells a URI.
    fn entity() -> FixtureEntity {
        FixtureEntity::from_expanded(&json!({
            "@id": "urn:root",
            "@type": ["https://example.com/T"],
            "https://example.com/a": [
                {
                    "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:x"}],
                    "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": "https://example.com/X"}]
                },
                {
                    "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:y"}],
                    "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": "urn:ngsi-ld:Dataset:other"}]
                }
            ],
            "https://example.com/p": [{"https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "urn:z"}]}]
        }))
    }

    fn expanded(q: &str) -> Filter<Expanded> {
        q.parse::<Filter<Written>>().expect("parses").into_expanded().expect("absolute names")
    }

    fn relationship(name: &str) -> AttributeIri {
        format!("https://example.com/{name}").parse().expect("an attribute name")
    }

    /// Clause 4.5.23.1: each object comes with the types its own instance
    /// declares it of.
    #[test]
    fn hop_steps_name_each_object_with_the_types_declared_of_it() {
        let entity = entity();
        let steps: Vec<(&str, Vec<String>)> = hop_steps(&entity, &relationship("a"))
            .map(|step| (step.object, step.object_types.iter().map(ToString::to_string).collect()))
            .collect();
        pretty_assertions::assert_eq!(steps, vec![("urn:x", vec!["https://example.com/X".to_owned()]), ("urn:y", Vec::new())]);
        pretty_assertions::assert_eq!(hop_steps(&entity, &relationship("p")).count(), 0, "a Property names no linked entity");
    }

    #[test]
    fn a_chain_holds_the_relationships_of_one_term_outermost_first() {
        let expr = expanded("\"https://example.com/a\"{\"https://example.com/b\"{\"https://example.com/c\"}}==1;\"https://example.com/p\"");
        let (a, b) = (relationship("a"), relationship("b"));
        pretty_assertions::assert_eq!(hop_chains(&expr), vec![vec![&a, &b]]);
        pretty_assertions::assert_eq!(hop_chains(&expanded("\"https://example.com/a\"==\"urn:x\"")), Vec::<Vec<&AttributeIri>>::new());
    }
}
