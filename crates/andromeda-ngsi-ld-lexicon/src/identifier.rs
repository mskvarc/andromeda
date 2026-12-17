//! The identifier a stored NGSI-LD resource is named by (ETSI GS CIM 009 clause 4.6.3).

use crate::{
    identifier_length::IdentifierTooLong,
    parsed_text::ParsedText,
    uri::{Uri, UriParseError},
};
use andromeda_configuration::schema::source_identifier::SourceIdentifier;
use derive_more::{AsRef, Deref, Display, Into};
use iri_rs::{Iri, IriBuf};
use serde::{Deserialize, Serialize};
use std::{borrow::Borrow, str::FromStr};
use thiserror::Error;
use url::Url;
use urn_rs::Urn;

/// The URI one stored resource is identified by: an Entity, a Subscription, a
/// Context Source Registration, a Snapshot, an `EntityMap`, a JSON-LD
/// `@context`, and the `datasetId` and `instanceId` of an attribute instance.
///
/// Every one of these is typed as a URI, the clause 4.6.3 data type, which no
/// clause bounds in length.
/// Each is nonetheless a key in a B-tree index, and PostgreSQL refuses a B-tree
/// entry larger than 2704 bytes, so an identifier is a [`Uri`] held to
/// [`IDENTIFIER_BYTE_LIMIT`] octets in the spelling it is stored and compared
/// in. That bound is Andromeda's own implementation limit, refused as
/// `BadRequestData` before anything reaches the store.
///
/// A reference to a resource (a Relationship's `object`, a member of a
/// `ListRelationship`'s `objectList`) is a plain [`Uri`] instead: it is never an
/// index key, so nothing but the request-body limit bounds it. A reference that
/// is longer than an identifier may be cannot name a stored resource, which is
/// what [`Identifier::try_from`] a [`Uri`] answers.
///
/// [`IDENTIFIER_BYTE_LIMIT`]: crate::identifier_length::IDENTIFIER_BYTE_LIMIT
#[derive(AsRef, Clone, Debug, Deref, Deserialize, Display, Eq, Hash, Into, PartialEq, Serialize)]
#[as_ref(forward)]
#[into(String, Uri)]
#[serde(try_from = "ParsedText<Self>", into = "Uri")]
#[display("{_0}")]
pub struct Identifier(Uri);

/// Why a string is not an [`Identifier`].
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum IdentifierParseError {
    /// The string is not a URI at all.
    #[error(transparent)]
    Malformed(#[from] UriParseError),
    /// The string is a URI, but longer than an identifier may be.
    #[error(transparent)]
    TooLong(#[from] IdentifierTooLong),
}

impl Identifier {
    /// The identifier as a string slice, in the spelling it is stored in.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Borrow the identifier as the URI it is.
    #[must_use]
    pub const fn as_uri(&self) -> &Uri {
        &self.0
    }

    /// An identifier from a fixed IRI literal the caller wrote.
    ///
    /// The literal's grammar is checked at compile time by `iri!`; its length
    /// is not, so the caller passing a literal it wrote is the guarantor that it
    /// is within [`IDENTIFIER_BYTE_LIMIT`]. This exists for built-in
    /// configuration defaults, where the literal is compile-time fixed and
    /// covered by a test, so no fallible construction belongs on the path.
    ///
    /// [`IDENTIFIER_BYTE_LIMIT`]: crate::identifier_length::IDENTIFIER_BYTE_LIMIT
    #[must_use]
    pub fn from_static(iri: Iri<&'static str>) -> Identifier {
        Identifier(Uri::from(IriBuf::from(iri)))
    }

    /// Wrap a URN whose spelling a crate-local parser has already held to the
    /// identifier bound.
    pub(crate) fn from_bounded_urn(urn: Urn) -> Identifier {
        Identifier(Uri::from(urn))
    }
}

// No derive produces `Borrow` for the field's own type through a newtype.
// Sound because the derived `Hash` and `Eq` forward to the wrapped `Uri`, so a
// map keyed by identifiers can be probed with a reference, which is how a
// Relationship's object finds the Entity it names.
impl Borrow<Uri> for Identifier {
    fn borrow(&self) -> &Uri {
        &self.0
    }
}

// The bound is what distinguishes an identifier from any other URI, so the
// conversion is fallible on length alone.
impl TryFrom<Uri> for Identifier {
    type Error = IdentifierTooLong;

    fn try_from(uri: Uri) -> Result<Identifier, IdentifierTooLong> {
        IdentifierTooLong::check(uri.as_str())?;
        Ok(Identifier(uri))
    }
}

// A URN is always a URI; only its length can refuse it.
impl TryFrom<Urn> for Identifier {
    type Error = IdentifierTooLong;

    fn try_from(urn: Urn) -> Result<Identifier, IdentifierTooLong> {
        Identifier::try_from(Uri::from(urn))
    }
}

// A WHATWG URL is held to the URI grammar first, then to the bound.
impl TryFrom<Url> for Identifier {
    type Error = IdentifierParseError;

    fn try_from(url: Url) -> Result<Identifier, IdentifierParseError> {
        Ok(Identifier::try_from(Uri::try_from(url)?)?)
    }
}

// The bound applies to the normalised spelling `Uri` parses into, because that
// is the one stored: the URL parser lengthens a string by percent-encoding an
// apostrophe in the query of a special scheme.
impl FromStr for Identifier {
    type Err = IdentifierParseError;

    fn from_str(raw: &str) -> Result<Identifier, IdentifierParseError> {
        Ok(Identifier::try_from(raw.parse::<Uri>()?)?)
    }
}

// The configuration holds the identifier to IRI syntax only; the bound is this
// type's, so the configured identifier is parsed like any other.
impl TryFrom<&SourceIdentifier> for Identifier {
    type Error = IdentifierParseError;

    fn try_from(configured: &SourceIdentifier) -> Result<Identifier, IdentifierParseError> {
        configured.as_str().parse()
    }
}

crate::impl_try_from_parsed_text!(Identifier);

#[cfg(test)]
mod tests {
    use crate::{
        identifier::{Identifier, IdentifierParseError},
        identifier_length::{IDENTIFIER_BYTE_LIMIT, IdentifierTooLong},
        uri::{Uri, UriParseError},
    };
    use andromeda_configuration::schema::source_identifier::SourceIdentifier;
    use pretty_assertions::assert_eq;
    use sonic_rs::error::Category;
    use url::Url;
    use urn_rs::Urn;

    /// A URN whose spelling is exactly `length` octets long.
    fn urn_of_length(length: usize) -> String {
        let prefix = "urn:ngsi-ld:Building:";
        format!("{prefix}{}", "a".repeat(length - prefix.len()))
    }

    #[test]
    fn an_identifier_is_admitted_at_the_limit_and_refused_one_octet_past_it() {
        let at_limit = urn_of_length(IDENTIFIER_BYTE_LIMIT);
        assert_eq!(at_limit.parse::<Identifier>().map(|id| id.as_str().to_owned()), Ok(at_limit.clone()));
        assert_eq!(
            urn_of_length(IDENTIFIER_BYTE_LIMIT + 1).parse::<Identifier>(),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    /// A non-ASCII IRI (clause 3.1 NOTE 2) counts each two-octet character
    /// twice: 502 of them after a 20-octet prefix reach 1024 octets, and 600
    /// after a 21-octet one pass the limit at well under 1024 characters.
    #[test]
    fn a_non_ascii_identifier_is_bounded_in_octets() {
        let at_limit = format!("urn:ngsi-ld:Ciudad:x{}", "\u{e9}".repeat(502));
        assert_eq!(at_limit.parse::<Identifier>().map(|id| id.as_str().len()), Ok(1024));
        assert_eq!(
            format!("{at_limit}a").parse::<Identifier>(),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1025 }))
        );
        assert_eq!(
            format!("urn:ngsi-ld:Building:{}", "\u{e9}".repeat(600)).parse::<Identifier>(),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1221 }))
        );
    }

    /// The URL parser percent-encodes an apostrophe in the query of a special
    /// scheme, although IETF RFC 3986 admits it there, so a 1023-octet URL with
    /// one apostrophe is stored as 1025 octets and is refused on that stored
    /// length.
    #[test]
    fn the_limit_applies_to_the_normalised_spelling() {
        let prefix = "https://example.com/?a'b";
        let raw = format!("{prefix}{}", "c".repeat(IDENTIFIER_BYTE_LIMIT - 1 - prefix.len()));
        assert_eq!(
            raw.parse::<Identifier>(),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    #[test]
    fn a_non_uri_is_malformed_rather_than_too_long() {
        let raw = format!("not a uri {}", "x".repeat(IDENTIFIER_BYTE_LIMIT));
        assert_eq!(raw.parse::<Identifier>(), Err(IdentifierParseError::Malformed(UriParseError)));
    }

    /// A reference is any URI; it is an identifier only when it is short enough
    /// to name a stored resource.
    #[test]
    fn a_uri_becomes_an_identifier_only_within_the_limit() {
        let short: Uri = urn_of_length(IDENTIFIER_BYTE_LIMIT).parse().expect("a URI");
        assert_eq!(Identifier::try_from(short.clone()).map(Uri::from), Ok(short));
        let long: Uri = urn_of_length(6000).parse().expect("a URI of any length");
        assert_eq!(Identifier::try_from(long), Err(IdentifierTooLong { length: 6000 }));
    }

    #[test]
    fn a_configured_source_identifier_converts_within_the_bound_and_is_refused_past_it() {
        let configured: SourceIdentifier = "urn:ngsi-ld:ContextSourceIdentity:node".parse().expect("an IRI");
        assert_eq!(
            Identifier::try_from(&configured).map(|identifier| identifier.as_str().to_owned()),
            Ok("urn:ngsi-ld:ContextSourceIdentity:node".to_owned())
        );
        let long: SourceIdentifier = urn_of_length(IDENTIFIER_BYTE_LIMIT + 1).parse().expect("an IRI of any length");
        assert_eq!(
            Identifier::try_from(&long),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    #[test]
    fn an_identifier_is_a_json_string_read_within_its_bound() {
        let identifier: Identifier = "urn:ngsi-ld:Building:001".parse().expect("a valid identifier");
        assert_eq!(sonic_rs::to_string(&identifier).expect("serialises"), "\"urn:ngsi-ld:Building:001\"");
        assert_eq!(
            sonic_rs::from_str::<Identifier>("\"urn:ngsi-ld:Building:001\"").expect("deserialises"),
            identifier
        );
        let refused = sonic_rs::from_str::<Identifier>(&format!("\"{}\"", urn_of_length(IDENTIFIER_BYTE_LIMIT + 1))).expect_err("past the bound");
        assert_eq!(refused.classify(), Category::TypeUnmatched);
    }

    #[test]
    fn a_foreign_urn_or_url_is_an_identifier_only_within_the_limit_and_the_uri_grammar() {
        let urn: Urn = urn_of_length(IDENTIFIER_BYTE_LIMIT + 1).parse().expect("a URN");
        assert_eq!(Identifier::try_from(urn), Err(IdentifierTooLong { length: 1025 }));
        let url = Url::parse(&format!("https://example.com/{}", "a".repeat(IDENTIFIER_BYTE_LIMIT))).expect("a URL");
        assert_eq!(
            Identifier::try_from(url),
            Err(IdentifierParseError::TooLong(IdentifierTooLong { length: 1044 }))
        );
        let spaced = Url::parse("urn:ngsi-ld:Building:has space").expect("the WHATWG parser keeps the space");
        assert_eq!(Identifier::try_from(spaced), Err(IdentifierParseError::Malformed(UriParseError)));
    }

    #[test]
    fn an_identifier_reads_as_the_uri_it_wraps() {
        let identifier: Identifier = "https://example.com/entity/1".parse().expect("a valid identifier");
        assert_eq!(identifier.as_str(), "https://example.com/entity/1");
        assert_eq!(identifier.as_uri().as_str(), "https://example.com/entity/1");
    }
}
