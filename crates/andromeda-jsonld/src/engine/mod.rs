//! Expanding and compacting NGSI-LD documents.
//!
//! [`processor::JsonLdEngine`] is the whole of the public surface;
//! [`builder::JsonLdEngineBuilder`] constructs it,
//! [`expansion_context::ExpansionContext`] is the processed context a typed
//! expansion reads, and [`context_compactor::ContextCompactor`] compacts the
//! documents of one operation against the context it processed once. Every
//! document the engine itself expands goes to the JSON-LD processor, which
//! resolves whatever contexts it names.

pub mod builder;
pub mod compaction_context;
pub mod context_compactor;
pub mod context_document;
pub mod context_document_check;
pub(crate) mod context_fault_reading;
pub(crate) mod context_syntax;
pub mod context_url;
pub(crate) mod core_iri_terms;
pub(crate) mod document_base;
/// The printed text of an expanded document, for tests outside the crate.
#[cfg(any(test, feature = "test-support"))]
pub mod expanded_document_text;
pub mod expanded_text;
pub mod expansion_context;
pub mod expansion_context_id;
pub mod key_expansion;
pub(crate) mod member_order;
pub mod options;
pub mod prefixed_name;
/// Engines for unit tests that resolve exactly the documents a test preloads.
#[cfg(test)]
pub(crate) mod preloaded_engine;
pub(crate) mod processed_context_cache;
pub(crate) mod processing_warning;
pub mod processor;
pub mod processor_text;
pub(crate) mod rolled_back_context;
pub mod term_lookup;
pub(crate) mod user_context_scan;
