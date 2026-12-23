//! The parts of an Entity filter an older specification version does not know.
//!
//! A Subscription forwarded to a source of an older version (clause 4.3.6.6)
//! carries filters over what that version's Entities can hold. Tables 4.3.6.8-1
//! and -2 say when each came to exist: an Entity has a Scope from 1.4, and a
//! `JsonProperty`, which `jsonKeys` names, from 1.8, the version whose query
//! language first follows a Relationship into the linked entity (clause 4.9).

use andromeda_ngsi_ld_lexicon::spec_version::SpecVersion;

/// A part of a filter that a specification version introduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterFeature {
    /// The Scope query, `scopeQ`.
    ScopeQuery,
    /// The `jsonKeys` that say which Attributes of a `q` hold raw JSON.
    JsonKeys,
    /// A path of a `q` that crosses a Relationship into the linked entity.
    LinkedEntityPath,
}

impl FilterFeature {
    /// Whether a source of the version `target` knows the feature. No target
    /// is a source of the version this broker conforms to.
    #[must_use]
    pub const fn is_known_to(self, target: Option<SpecVersion>) -> bool {
        let introduced = match self {
            FilterFeature::ScopeQuery => SpecVersion::V1_4,
            FilterFeature::JsonKeys | FilterFeature::LinkedEntityPath => SpecVersion::V1_8,
        };
        match target {
            Some(target) => !target.precedes(introduced),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::version::filter_feature::FilterFeature;
    use andromeda_ngsi_ld_lexicon::spec_version::SpecVersion;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_source_knows_a_feature_from_the_version_that_introduced_it() {
        for (feature, before, from) in [
            (FilterFeature::ScopeQuery, SpecVersion::V1_3, SpecVersion::V1_4),
            (FilterFeature::JsonKeys, SpecVersion::new(1, 7), SpecVersion::V1_8),
            (FilterFeature::LinkedEntityPath, SpecVersion::new(1, 7), SpecVersion::V1_8),
        ] {
            assert_eq!(feature.is_known_to(Some(before)), false, "{feature:?}");
            assert_eq!(feature.is_known_to(Some(from)), true, "{feature:?}");
            assert_eq!(feature.is_known_to(None), true, "{feature:?}");
        }
    }
}
