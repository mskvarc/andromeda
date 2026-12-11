//! A notification as the bytes every transport sends.
//!
//! The notification is written once, by whoever knows what it says, and every
//! transport sends that text: the HTTP body as it is, the MQTT envelope with it
//! as its `body`. No transport reads the document back, and none writes it a
//! second time. Every delivery attempt shares the one text; handing it to a
//! transport copies nothing.

use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_lexicon::ngsi_ld_urn::NotificationIdParseError;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use bytes::Bytes;
use serde::Serialize;
use thiserror::Error;

/// Why a notification could not be written.
#[derive(Debug, Error)]
pub enum NotificationWriteError {
    /// No notification identifier could be minted.
    #[error("the notification identifier could not be minted: {0}")]
    Identifier(#[from] NotificationIdParseError),
    /// The notification could not be written.
    #[error("the notification could not be written: {}", JsonErrorText::new(.0))]
    Written(#[from] sonic_rs::Error),
}

/// A written notification, shared by every delivery attempt.
#[derive(Debug, Clone)]
pub struct NotificationBody {
    /// The written notification.
    json: RawJson,
}

impl NotificationBody {
    /// The notification `document`, written.
    ///
    /// # Errors
    ///
    /// Returns the [`sonic_rs::Error`] `document` cannot be written with.
    pub fn written<T: Serialize + ?Sized>(document: &T) -> Result<NotificationBody, sonic_rs::Error> {
        RawJson::of(document).map(NotificationBody::new)
    }

    /// A notification already written as `json`.
    #[must_use]
    pub const fn new(json: RawJson) -> NotificationBody {
        NotificationBody { json }
    }

    /// The written notification.
    #[must_use]
    pub const fn json(&self) -> &RawJson {
        &self.json
    }

    /// The written notification's text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.json.text()
    }

    /// The written notification's bytes, sharing the text rather than copying
    /// it.
    #[must_use]
    pub fn bytes(&self) -> Bytes {
        Bytes::from_owner(self.json.clone())
    }
}

#[cfg(test)]
mod tests {
    use crate::notification_body::NotificationBody;
    use andromeda_json_literal::raw_json::RawJson;

    #[test]
    fn a_written_notification_keeps_its_text() {
        let document = RawJson::validated(r#"{"id":"urn:ngsi-ld:Notification:1","data":[0.100000000000000005,1E2,-0]}"#.to_owned()).expect("JSON");
        let body = NotificationBody::written(&document).expect("written");
        pretty_assertions::assert_eq!(body.text(), r#"{"id":"urn:ngsi-ld:Notification:1","data":[0.100000000000000005,1E2,-0]}"#);
    }

    #[test]
    fn the_bytes_of_a_notification_are_its_text() {
        let body = NotificationBody::written(&RawJson::validated(r#"{"id":"urn:ngsi-ld:Notification:1"}"#.to_owned()).expect("JSON")).expect("written");
        pretty_assertions::assert_eq!(&body.bytes()[..], body.text().as_bytes());
    }
}
