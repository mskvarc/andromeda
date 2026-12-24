//! The targets a request has asked the context sources for (clause 4.5.23.1).
//!
//! Several hops may name one entity, and it is asked for once. A registration
//! is matched by the type of what is asked for (clause 5.12), so a Relationship
//! declaring the entity of another type asks for it again under that type.

use crate::port::linked_target::LinkedTarget;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use std::collections::HashMap;

/// The types each target was asked for as.
#[derive(Debug, Default)]
pub(crate) struct AskedTargets(HashMap<Identifier, Vec<EntityTypeName>>);

impl AskedTargets {
    /// Those of `targets` still to be asked for, taken as asked from here on.
    pub(crate) fn admit(&mut self, targets: Vec<LinkedTarget>) -> Vec<LinkedTarget> {
        targets
            .into_iter()
            .filter(|target| {
                let types = self.0.entry(target.id.clone()).or_default(); // clone: the target is handed to the sources
                let known = types.len();
                for object_type in &target.object_types {
                    if !types.contains(object_type) {
                        types.push(object_type.clone()); // clone: the target is handed to the sources
                    }
                }
                types.len() > known
            })
            .collect()
    }

    /// How many entities were asked for.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use crate::{port::linked_target::LinkedTarget, query::asked_targets::AskedTargets};

    fn target(id: &str, object_type: &str) -> LinkedTarget {
        LinkedTarget {
            id: id.parse().expect("an identifier"),
            object_types: vec![format!("https://example.com/{object_type}").parse().expect("a type")],
        }
    }

    #[test]
    fn an_entity_is_asked_for_once_under_each_type() {
        let mut asked = AskedTargets::default();
        let admitted =
            |asked: &mut AskedTargets, targets: Vec<LinkedTarget>| asked.admit(targets).into_iter().map(|target| target.id.to_string()).collect::<Vec<_>>();
        pretty_assertions::assert_eq!(
            admitted(&mut asked, vec![target("urn:r:1", "Room"), target("urn:r:2", "Room")]),
            ["urn:r:1", "urn:r:2"]
        );
        pretty_assertions::assert_eq!(admitted(&mut asked, vec![target("urn:r:2", "Room"), target("urn:r:3", "Room")]), ["urn:r:3"]);
        pretty_assertions::assert_eq!(admitted(&mut asked, vec![target("urn:r:1", "Hall"), target("urn:r:3", "Room")]), ["urn:r:1"]);
        pretty_assertions::assert_eq!(asked.len(), 3);
    }
}
