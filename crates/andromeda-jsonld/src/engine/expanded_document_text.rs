//! An expanded document printed as the processor prints it, for tests that
//! read the processor's expansion as JSON text.

use iri_rs::IriBuf;
use jsonld::{BlankIdBuf, ExpandedDocument};
use jsonld_syntax::IntoJsonWithContext;
use jstrict::Print;
use rdfx::vocabulary::no_vocabulary;

/// `document` as compact JSON text, members in the order the processor holds
/// them.
#[must_use]
pub fn expanded_document_text(document: ExpandedDocument<IriBuf, BlankIdBuf>) -> String {
    document.into_json_with(no_vocabulary()).compact_print().to_string()
}
