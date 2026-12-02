//! The `@id` of a node the walk writes, held as the term IRI compaction reads.
//!
//! Compaction reads a node reference's `@id` twice: term selection asks
//! whether it compacts to a term whose IRI mapping it is, and value
//! compaction compacts it (JSON-LD 1.1 API sections 6.2.2 and 6.3). Both read
//! it as a JSON-LD term, so it is held as one. An identifier the store holds
//! validated (an entity `@id`, a Relationship object, a `datasetId`) becomes
//! that term without being parsed again; a name the model holds as text (a
//! type, an `objectType`) is parsed once per request and shared.

use crate::{name_facts::NameFacts, reserved_terms::IriTerm};
use andromeda_ngsi_ld_entity::node_id::NodeId;
use andromeda_ngsi_ld_lexicon::uri::{Uri, UriView};
use jsonld::{BlankIdBuf, Id, IriBuf, Term};
use std::sync::Arc;

/// A JSON-LD node identifier.
pub(crate) type NodeIdentifier = Id<IriBuf, BlankIdBuf>;

/// The `@id` of a node, as a term.
#[derive(Clone, Debug)]
pub(crate) enum NodeTarget {
    /// An identifier built for this node.
    Owned(IriTerm),
    /// A name the request parsed once, with what it has learnt about it.
    Shared(Arc<NameFacts>),
}

impl NodeTarget {
    /// The `@id` a URI the store holds names.
    pub(crate) fn stored(uri: &Uri) -> NodeTarget {
        NodeTarget::Owned(Term::Id(stored_identifier(uri)))
    }

    /// The `@id` of a node of a structured value.
    pub(crate) fn of_node_id(id: &NodeId) -> NodeTarget {
        match id {
            NodeId::Uri(uri) => NodeTarget::stored(uri),
            NodeId::Blank(_) | NodeId::Verbatim(_) => NodeTarget::Owned(Term::Id(node_identifier(id.as_str()))),
        }
    }

    /// The `@id` as a term.
    pub(crate) fn term(&self) -> &IriTerm {
        match self {
            NodeTarget::Owned(term) => term,
            NodeTarget::Shared(facts) => facts.term(),
        }
    }

    /// The `@id` as a node identifier: always, for every target is built from
    /// one.
    pub(crate) fn id(&self) -> Option<&NodeIdentifier> {
        match self.term() {
            Term::Id(id) => Some(id),
            Term::Null | Term::Keyword(_) => None,
        }
    }
}

/// The `@id` of a node, read as the processor reads one: an IRI, a blank node
/// identifier, or a string kept as an invalid identifier.
pub(crate) fn node_identifier(text: &str) -> NodeIdentifier {
    Id::from_string(text.to_owned())
}

/// The node identifier a URI the store holds is, without validating it again.
///
/// It is the identifier [`node_identifier`] reads from the URI's spelling. A
/// URN is held to the IETF RFC 8141 grammar, whose every spelling is an IETF
/// RFC 3986 URI and so an RFC 3987 IRI; an IRI form was validated when it was
/// built. Only the spelling of a URL, which the WHATWG parser normalised, is
/// read as any text is.
pub(crate) fn stored_identifier(uri: &Uri) -> NodeIdentifier {
    match uri.view() {
        UriView::Urn(urn) => Id::iri(IriBuf::parse_unchecked(urn.as_str().to_owned())),
        UriView::Iri(iri) => Id::iri(iri.clone()),
        UriView::Url(url) => node_identifier(url.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use crate::node_target::{node_identifier, stored_identifier};
    use andromeda_ngsi_ld_lexicon::uri::{Uri, UriView};

    /// The form a URI was parsed as.
    fn form(uri: &Uri) -> &'static str {
        match uri.view() {
            UriView::Urn(_) => "urn",
            UriView::Url(_) => "url",
            UriView::Iri(_) => "iri",
        }
    }

    #[test]
    fn a_stored_uri_is_the_identifier_its_text_parses_to() {
        let cases = [
            ("urn:ngsi-ld:Vehicle:1", "urn"),
            ("URN:NGSI-LD:Vehicle:a%2fb?+r?=q#f", "urn"),
            ("https://example.com/a/b?c=d#e", "url"),
            ("http://Example.COM:80/x/../y", "url"),
            ("urn:ngsi-ld:Ciudad:Par\u{ed}s", "iri"),
            ("https://ex\u{e4}mple.org/x", "iri"),
        ];
        for (written, expected_form) in cases {
            let uri: Uri = written.parse().expect("a URI");
            pretty_assertions::assert_eq!(form(&uri), expected_form, "{written}");
            pretty_assertions::assert_eq!(stored_identifier(&uri), node_identifier(uri.as_str()), "{written}");
        }
    }
}
