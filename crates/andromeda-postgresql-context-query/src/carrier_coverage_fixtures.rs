//! The dictionary the carrier coverage and carrier coverage page tests read
//! against.

use crate::geo_page_fixtures::iri;
use andromeda_postgresql_query::query_names::QueryNames;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};

/// `speed` at key 31, `status` at 32; `Vehicle` at type key 7, `Bus` at 8.
pub(crate) fn names() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::from_pairs(
            [("speed", 31), ("status", 32)].map(|(name, key)| (iri(name).as_str().parse().expect("valid name"), AttributeNameKey::from(key))),
        ),
        types: ResolvedNames::from_pairs(
            [("Vehicle", 7), ("Bus", 8)].map(|(name, key)| (iri(name).as_str().parse().expect("valid type name"), EntityTypeNameKey::from(key))),
        ),
        ..QueryNames::default()
    }
}
