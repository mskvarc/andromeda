//! What a forwarded write addresses at a source, below the entity it names.

use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};

/// The segment an attribute path hangs below (clauses 6.6 to 6.7 and 6.20 to 6.22).
const ATTRIBUTES_SEGMENT: &str = "attrs";

/// The part of an entity, or of its temporal evolution, a write addresses.
///
/// Each name is held as the one path segment it is. An IRI holds `/` and may hold `..`, so
/// a path put together as text and split again would address another resource.
#[derive(Debug, Clone, Copy)]
pub enum WrittenPart<'a> {
    /// The whole of it (clauses 6.4, 6.5, 6.18 and 6.19).
    Whole,
    /// The collection of its Attributes (clauses 6.6 and 6.20).
    Attributes,
    /// One Attribute (clauses 6.7 and 6.21).
    Attribute(&'a AttributeName),
    /// One instance of an Attribute in its temporal evolution (clause 6.22).
    Instance {
        /// The Attribute.
        attribute: &'a AttributeName,
        /// The `instanceId`.
        instance: &'a Identifier,
    },
}

impl<'a> WrittenPart<'a> {
    /// The Attribute the write names, as the client wrote it.
    #[must_use]
    pub const fn attribute(self) -> Option<&'a AttributeName> {
        match self {
            WrittenPart::Whole | WrittenPart::Attributes => None,
            WrittenPart::Attribute(attribute) | WrittenPart::Instance { attribute, .. } => Some(attribute),
        }
    }

    /// The path segments of the part below the entity, with `spelled` for the Attribute the
    /// write names (clause 4.3.6.6).
    pub(crate) fn segments(self, spelled: Option<&'a AttributeName>) -> Vec<&'a str> {
        let named = spelled.or(self.attribute()).map(AttributeName::as_str);
        match self {
            WrittenPart::Whole => Vec::new(),
            WrittenPart::Attributes => vec![ATTRIBUTES_SEGMENT],
            WrittenPart::Attribute(_) => [ATTRIBUTES_SEGMENT].into_iter().chain(named).collect(),
            WrittenPart::Instance { instance, .. } => [ATTRIBUTES_SEGMENT].into_iter().chain(named).chain([instance.as_str()]).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::written_part::WrittenPart;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};

    fn name(raw: &str) -> AttributeName {
        raw.parse().expect("an attribute name")
    }

    /// An Attribute named like the collection replaces only itself.
    #[test]
    fn a_part_is_addressed_with_the_spelling_of_its_attribute() {
        let instance: Identifier = "urn:ngsi-ld:instance:1".parse().expect("an identifier");
        let (speed, attrs, spelled) = (name("speed"), name("attrs"), name("https://example.org/velocity"));
        for (part, spelled, segments) in [
            (WrittenPart::Whole, None, vec![]),
            (WrittenPart::Attributes, None, vec!["attrs"]),
            (WrittenPart::Attribute(&speed), None, vec!["attrs", "speed"]),
            (WrittenPart::Attribute(&speed), Some(&spelled), vec!["attrs", "https://example.org/velocity"]),
            (WrittenPart::Attribute(&attrs), Some(&attrs), vec!["attrs", "attrs"]),
            (
                WrittenPart::Instance {
                    attribute: &speed,
                    instance: &instance,
                },
                Some(&spelled),
                vec!["attrs", "https://example.org/velocity", "urn:ngsi-ld:instance:1"],
            ),
        ] {
            pretty_assertions::assert_eq!(part.segments(spelled), segments, "{part:?}");
        }
    }
}
