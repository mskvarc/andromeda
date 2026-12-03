//! What a type IRI compacts to as an `@type` value.
//!
//! The compacted type of a name is remembered for the request, and a node's
//! type name is checked against the name grammar (ETSI GS CIM 009 v1.9.1
//! clause 4.6.2) once, when it is compacted: a type that is an entity type
//! name is written as that name, which the compact model takes for an
//! entity's `type` without checking the string again. The type of an
//! attribute family or of a geometry is read by the model as a class, not as
//! a name, and stays the string it compacts to.

use crate::compacted::Compacted;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use derive_more::From;
use std::{str::FromStr, sync::Arc};

/// What a type IRI compacts to.
#[derive(Clone, Debug, From, PartialEq, Eq)]
pub(crate) enum CompactedType {
    /// The compacted string, not checked as a name.
    Text(Arc<str>),
    /// The compacted string, checked as the entity type name it is.
    Name(Arc<EntityTypeName>),
}

impl CompactedType {
    /// The compacted string `text`, held as the entity type name it is when
    /// the grammar admits it.
    pub(crate) fn checked(text: Arc<str>) -> CompactedType {
        match EntityTypeName::from_str(&text) {
            Ok(name) => CompactedType::Name(Arc::new(name)),
            Err(_) => CompactedType::Text(text),
        }
    }

    /// The compacted value the type is written as.
    pub(crate) fn compacted<'a>(&self) -> Compacted<'a> {
        match self {
            CompactedType::Text(text) => Compacted::String(Arc::clone(text)),
            CompactedType::Name(name) => Compacted::TypeName(Arc::clone(name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::compacted_type::CompactedType;
    use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
    use std::sync::Arc;

    #[test]
    fn a_checked_type_is_the_entity_type_name_its_string_parses_to() {
        for raw in ["Vehicle", "ex:Vehicle", "https://example.com/types#Vehicle"] {
            pretty_assertions::assert_eq!(
                CompactedType::checked(Arc::from(raw)),
                CompactedType::Name(Arc::new(raw.parse::<EntityTypeName>().expect(raw)))
            );
        }
    }

    #[test]
    fn a_type_the_grammar_refuses_stays_its_string() {
        for raw in ["Bio-geographicalRegion", "two words"] {
            pretty_assertions::assert_eq!(CompactedType::checked(Arc::from(raw)), CompactedType::Text(Arc::from(raw)), "{raw}");
        }
    }
}
