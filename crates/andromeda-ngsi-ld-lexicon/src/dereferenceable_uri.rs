//! A dereferenceable URI that survives a round trip unchanged.
//!
//! ETSI GS CIM 009 v1.9.1 Table 5.2.9-1 restricts a Context Source
//! Registration's `endpoint` to "a dereferenceable URI", and Table 5.2.15-1
//! says the same of a Subscription's notification endpoint `uri`. A
//! [`url::Url`] is what decides that: it is the type the broker later builds a
//! forwarded request from, so a value it cannot parse is not dereferenceable.
//!
//! What a `Url` is not is a faithful record of what the writer sent. Parsing
//! normalizes: `http://host:1026` gains the empty path it implies and comes
//! back as `http://host:1026/`, a scheme and host are lower-cased, a default
//! port is dropped. Clause 5.2.2 makes the members a Context Producer supplies
//! ones the broker stores and serves back, and none of the three tables that
//! define these members admits a canonical form in place of the written one, so
//! a client that registers `http://my.csource.org:1026` has to read
//! `http://my.csource.org:1026` back.
//!
//! This type therefore keeps both: the text exactly as written, which is what
//! serializes, and the parsed URL, which is what the broker dereferences.
//!
//! It decides no scheme: a URI of any scheme the URL parser reads is held, and
//! the owner of the endpoint (a notification sender, a forwarder) admits the
//! schemes it can reach.

use derive_more::{AsRef, Display};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as DeserializeError};
use std::str::FromStr;
use thiserror::Error;
use url::Url;

/// A URI that parses as a dereferenceable URL and renders as it was written.
///
/// Equality is the written spelling, and needs no field to be excluded from it:
/// the spelling is what the parse consumed, so it decides the URL rather than
/// standing beside it. Two values that render differently are two different
/// things to serve back, which is the distinction this type exists to keep; a
/// caller asking instead where a request would go compares [`Self::url`].
#[derive(AsRef, Clone, Debug, Display, Eq, Hash, PartialEq)]
#[display("{written}")]
pub struct DereferenceableUri {
    /// The URI exactly as its writer spelled it.
    #[as_ref(str)]
    written: String,
    /// The parsed form every request against this URI is built from.
    dereferenced: Url,
}

/// A URI that cannot be dereferenced.
#[derive(Debug, Error)]
#[error("value is not a dereferenceable URI: {source}")]
pub struct NotDereferenceable {
    /// Why the URL parser refused it.
    source: url::ParseError,
}

impl DereferenceableUri {
    /// The URL a request against this URI is built from.
    #[must_use]
    pub const fn url(&self) -> &Url {
        &self.dereferenced
    }

    /// The URI as its writer spelled it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.written
    }
}

// Validating parser: the URL decides whether the value is dereferenceable at
// all, and the input decides how it renders. No derive pairs the two.
impl FromStr for DereferenceableUri {
    type Err = NotDereferenceable;

    fn from_str(value: &str) -> Result<DereferenceableUri, NotDereferenceable> {
        match Url::parse(value) {
            Ok(dereferenced) => Ok(DereferenceableUri {
                written: value.to_owned(),
                dereferenced,
            }),
            Err(source) => Err(NotDereferenceable { source }),
        }
    }
}

// A URL that was already parsed has no written spelling of its own, so it
// renders canonically. `From` rather than `TryFrom` because every `Url` is by
// construction dereferenceable.
impl From<Url> for DereferenceableUri {
    fn from(dereferenced: Url) -> DereferenceableUri {
        DereferenceableUri {
            written: dereferenced.as_str().to_owned(),
            dereferenced,
        }
    }
}

// Serialization is the written spelling, which is the whole point of the type;
// deserialization validates through the URL parser.
impl Serialize for DereferenceableUri {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.written)
    }
}

impl<'de> Deserialize<'de> for DereferenceableUri {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<DereferenceableUri, D::Error> {
        let written = String::deserialize(deserializer)?;
        written.parse().map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use crate::dereferenceable_uri::DereferenceableUri;
    use sonic_rs::error::Category;
    use url::Url;

    /// A trailing slash, a path, a query, a fragment, an IPv6 host and an
    /// upper-case scheme and host survive as written, where a bare `Url`
    /// would normalise them.
    #[test]
    fn a_written_uri_is_kept_verbatim() {
        for row in [
            "http://my.csource.org:1026/",
            "http://my.csource.org:1026/ngsi-ld/v1",
            "http://localhost:1026/broker",
            "http://[::1]:1026/csource",
            "http://host/path?x=1",
            "http://host/path#top",
            "HTTP://My.CSource.org",
            "http://host:80/",
        ] {
            pretty_assertions::assert_eq!(
                row.parse::<DereferenceableUri>().map(|uri| uri.as_str().to_owned()).ok(),
                Some(row.to_owned()),
                "{row}"
            );
        }
    }

    #[test]
    fn a_uri_of_any_scheme_the_url_parser_reads_is_held_as_written() {
        for row in ["urn:ngsi-ld:x", "mailto:a@example.org", "mqtt://broker:1883/topic"] {
            pretty_assertions::assert_eq!(
                row.parse::<DereferenceableUri>().map(|uri| uri.as_str().to_owned()).ok(),
                Some(row.to_owned()),
                "{row}"
            );
        }
    }

    #[test]
    fn a_dereferenceable_uri_is_a_json_string_in_its_written_spelling() {
        let endpoint: DereferenceableUri = "http://my.csource.org:1026".parse().expect("a dereferenceable URI");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&endpoint).expect("serialises"), "\"http://my.csource.org:1026\"");
        let decoded: DereferenceableUri = sonic_rs::from_str("\"http://my.csource.org:1026\"").expect("deserialises");
        pretty_assertions::assert_eq!(decoded, endpoint);
        let refused = sonic_rs::from_str::<DereferenceableUri>("\"/broker1\"").expect_err("a relative reference");
        pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched);
    }

    #[test]
    fn two_spellings_of_one_destination_are_two_uris_with_one_url() {
        let written: DereferenceableUri = "http://my.csource.org:1026".parse().expect("a dereferenceable URI");
        let slashed: DereferenceableUri = "http://my.csource.org:1026/".parse().expect("a dereferenceable URI");
        assert_ne!(written, slashed);
        pretty_assertions::assert_eq!(written.url(), slashed.url());
    }

    #[test]
    fn an_authority_only_uri_keeps_the_spelling_it_was_written_with() {
        let endpoint: DereferenceableUri = "http://my.csource.org:1026".parse().expect("a dereferenceable URI");
        pretty_assertions::assert_eq!(endpoint.as_str(), "http://my.csource.org:1026");
        pretty_assertions::assert_eq!(endpoint.url().as_str(), "http://my.csource.org:1026/");
    }

    /// Table 5.2.9-1 restricts the member to a dereferenceable URI, so a
    /// relative reference is refused rather than resolved against something.
    #[test]
    fn a_relative_reference_is_not_dereferenceable() {
        let error = "/broker1".parse::<DereferenceableUri>().expect_err("a relative reference is refused");
        pretty_assertions::assert_eq!(error.source, url::ParseError::RelativeUrlWithoutBase);
    }

    /// A URL that reached the broker already parsed has no written spelling of
    /// its own, so it renders canonically.
    #[test]
    fn a_parsed_url_renders_canonically() {
        let endpoint = DereferenceableUri::from(Url::parse("http://my.csource.org:1026").expect("a valid URL"));
        pretty_assertions::assert_eq!(endpoint.as_str(), "http://my.csource.org:1026/");
    }
}
