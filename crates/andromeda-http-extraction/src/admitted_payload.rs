//! A request payload whose text the admission walk accepted, held as it was
//! received until it is decoded.
//!
//! The walk reads every token of the text, refuses text that is no single
//! JSON value (IETF RFC 8259 section 2) and every string and member name that
//! is no UTF-8, so the payload is decoded as the one JSON value it is without
//! its grammar being checked a second time. Only a walk that accepted a text
//! makes a payload of it.

use crate::body_text::{BodyText, TextAdmitted};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_number::json_value::{json_text::json_text, json_whitespace::without_surrounding_whitespace, text_admission::JsonTextRefusal};
use axum::body::Bytes;

/// A request payload whose text the admission walk accepted.
#[derive(Clone, Debug)]
pub struct AdmittedPayload(Bytes);

impl AdmittedPayload {
    /// The payload `text`, which the walk that handed out the proof taken
    /// beside it accepted.
    pub(crate) const fn new(text: Bytes, _admitted: TextAdmitted) -> AdmittedPayload {
        AdmittedPayload(text)
    }

    /// The payload `text`, admitted as the text of one batch item is: its
    /// numbers, strings and member names checked, and no limit on its values.
    ///
    /// # Errors
    ///
    /// Returns the [`JsonTextRefusal`] of a text the admission refuses.
    pub fn admit(text: Bytes) -> Result<AdmittedPayload, JsonTextRefusal> {
        let (_, admitted) = BodyText::admit_item(&text);
        let admitted = admitted?;
        Ok(AdmittedPayload::new(text, admitted))
    }

    /// The text as received.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// How many bytes the text is written in.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the text is written in no byte, which no admitted text is.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The text as received, given up.
    #[must_use]
    pub fn into_bytes(self) -> Bytes {
        self.0
    }

    /// The one JSON value the text is, without the whitespace around it.
    ///
    /// # Errors
    ///
    /// Returns the reader's syntax error for bytes that are no UTF-8, which
    /// an admitted text never holds: the bytes are checked once more because
    /// a text is lent only as checked UTF-8.
    pub fn piece(&self) -> Result<JsonPiece<'_>, sonic_rs::Error> {
        json_text(&self.0).map(|text| JsonPiece::new(without_surrounding_whitespace(text)))
    }
}
