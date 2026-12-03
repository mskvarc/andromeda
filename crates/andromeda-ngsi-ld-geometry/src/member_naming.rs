//! How a reader of a geometry object names the members it was written with.
//!
//! A `GeoJSON` text names each member as written (IETF RFC 7946 section 3):
//! the clause 4.7.2 string, a stored geometry. A geometry written as a JSON
//! object in an NGSI-LD document (a `GeoProperty` value, a registration's
//! `location`, `observationSpace` or `operationSpace`) is part of the
//! document, expanded with it (ETSI GS CIM 009 v1.9.1 clause 4.7.2), so its
//! `type` is the Core @context's term for `@type` and its `id` the term for
//! `@id`, and clause 4.4 lets a request write either keyword in place of its
//! term. Only such a geometry reads the two keyword spellings.

use crate::geometry_member_reading::GeometryKey;
use andromeda_ngsi_ld_vocabulary::keyword;

/// How the members of a geometry object are named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberNaming {
    /// A `GeoJSON` text: a member is named as written.
    GeoJson,
    /// A geometry object of an NGSI-LD document: `@type` names the member
    /// `type`, and `@id` names the foreign member `id` (clause 4.4).
    NgsiLdDocument,
}

impl MemberNaming {
    /// The member a name none of the members RFC 7946 describes for a geometry
    /// object names.
    pub(crate) fn unlisted_member(self, name: &str) -> GeometryKey {
        match (self, name) {
            (MemberNaming::NgsiLdDocument, keyword::TYPE) => GeometryKey::Type,
            (MemberNaming::NgsiLdDocument, keyword::ID) => GeometryKey::Other(Box::from(keyword::ID_ALIAS)),
            (MemberNaming::GeoJson | MemberNaming::NgsiLdDocument, other) => GeometryKey::Other(Box::from(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{geometry_member_reading::GeometryKey, member_naming::MemberNaming};

    #[test]
    fn a_document_names_the_keyword_spellings_as_their_members() {
        let other = |name: &str| GeometryKey::Other(Box::from(name));
        pretty_assertions::assert_eq!(MemberNaming::NgsiLdDocument.unlisted_member("@type"), GeometryKey::Type);
        pretty_assertions::assert_eq!(MemberNaming::NgsiLdDocument.unlisted_member("@id"), other("id"));
        pretty_assertions::assert_eq!(MemberNaming::GeoJson.unlisted_member("@type"), other("@type"));
        pretty_assertions::assert_eq!(MemberNaming::GeoJson.unlisted_member("@id"), other("@id"));
        for naming in [MemberNaming::GeoJson, MemberNaming::NgsiLdDocument] {
            pretty_assertions::assert_eq!(naming.unlisted_member("title"), other("title"), "{naming:?}");
        }
    }
}
