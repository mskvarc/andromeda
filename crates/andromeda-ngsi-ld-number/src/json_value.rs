//! Reading and checking untyped JSON text with every number's spelling kept.

mod admission_walk;
pub mod json_error_text;
pub mod json_pointer;
pub mod json_text;
pub mod json_tokens;
pub mod json_whitespace;
pub mod open_member_names;
pub mod reader_tokens;
mod refusal_scope;
pub mod text_admission;
pub mod text_observer;
pub mod value_census;

/// The deepest container nesting the broker admits in one JSON text: 127
/// nested arrays and objects are read, the 128th is refused where it opens.
///
/// The limit is the broker's own policy, held by every walk over a text a
/// client sends (the admission of a request body, the census of its values,
/// the admission of a JSON literal), so a text it admits can be decoded,
/// stored and written back by every reader of it.
pub const JSON_NESTING_LIMIT: usize = 127;
