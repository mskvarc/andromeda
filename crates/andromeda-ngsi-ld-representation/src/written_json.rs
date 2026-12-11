//! Test fixtures: a JSON document written out as text, so that the compact
//! node reading is exercised on the text form a request arrives in.

use andromeda_json_literal::piece::JsonPiece;
use sonic_rs::Value;

/// One JSON document held as the text the JSON writer writes for it.
pub(crate) struct WrittenJson(String);

impl WrittenJson {
    /// The text of `value`, held as one JSON document.
    pub(crate) fn of(value: &Value) -> WrittenJson {
        WrittenJson(sonic_rs::to_string(value).expect("a value is written as JSON"))
    }

    /// The compact node the document reads as.
    pub(crate) fn node(&self) -> JsonPiece<'_> {
        JsonPiece::new(&self.0)
    }
}
