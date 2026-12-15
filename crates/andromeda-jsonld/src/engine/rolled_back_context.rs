//! The contexts a context that does not propagate rolls back to, with the core
//! context in force.
//!
//! JSON-LD 1.1 keeps, beside a context that does not propagate, the active
//! context that was in force before it, and reads every node object below the
//! one whose context it is under that previous context (JSON-LD 1.1 API,
//! Context Processing step 3, Expansion algorithm step 7), and compacts every
//! node object under it (Compaction algorithm step 2). The broker processes
//! the core context after the request's own contexts, so the context in force
//! before one of them holds no core term. Clause 4.4 of ETSI GS CIM 009 v1.9.1
//! makes the core context "implicitly present when processing" context
//! information, and clause 5.5.7 gives it "absolute precedence, regardless of
//! the position of the Core @context": the core context is processed over each
//! previous context as well, so an attribute instance below an entity read
//! under such a context still reads `type` and `value` as the core context
//! defines them, while the request's own terms are rolled back as JSON-LD rolls
//! them back.

use crate::{
    context_spec::ContextSpec,
    engine::{context_syntax::context_syntax, processing_warning::LoggedWarnings},
    error::JsonLdError,
    loader::{error::LoaderError, http::HttpContextLoader},
};
use iri_rs::IriBuf;
use jsonld::{
    Context as ActiveContext,
    context_processing::{Error as ProcessingError, Options as ProcessingOptions, Process},
};
use rdfx::{BlankIdBuf, vocabulary::no_vocabulary_mut};

/// Why the contexts `active` rolls back to could not be given the core
/// context.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RolledBackContextError {
    /// The core context reference was not read as a context.
    #[error(transparent)]
    CoreSyntax(Box<JsonLdError>),
    /// The core context did not process over a previous context.
    #[error(transparent)]
    Processing(Box<ProcessingError<LoaderError>>),
}

/// `active` with the core context processed, with `options`, over each
/// context it rolls back to, the deepest first, and each of them then taken
/// through `finish`, which the caller has taken `active` itself through.
///
/// A context that rolls back to none is returned as it is.
///
/// # Errors
///
/// Returns [`RolledBackContextError::Processing`] when the core context does
/// not process over a previous context, as when a term the request protected
/// there is one the core context defines.
pub(crate) async fn with_core_in_rolled_back_contexts(
    mut active: ActiveContext<IriBuf, BlankIdBuf>,
    loader: &HttpContextLoader,
    options: ProcessingOptions,
    finish: impl Fn(ActiveContext<IriBuf, BlankIdBuf>) -> ActiveContext<IriBuf, BlankIdBuf>,
) -> Result<ActiveContext<IriBuf, BlankIdBuf>, RolledBackContextError> {
    if active.previous_context().is_none() {
        return Ok(active);
    }
    let core = context_syntax(ContextSpec::core_only().resolved_context()).map_err(|error| RolledBackContextError::CoreSyntax(Box::new(error)))?;
    let mut previous_contexts = Vec::new();
    let mut cursor = active.previous_context();
    while let Some(previous) = cursor {
        previous_contexts.push(previous);
        cursor = previous.previous_context();
    }
    let mut rebuilt: Option<ActiveContext<IriBuf, BlankIdBuf>> = None;
    for previous in previous_contexts.into_iter().rev() {
        // Processing starts from a clone of `previous`, which keeps the context
        // `previous` rolls back to; the one rebuilt with the core takes its place.
        let mut with_core = core
            .process_full(no_vocabulary_mut(), previous, loader, None, options, LoggedWarnings)
            .await
            .map_err(|error| RolledBackContextError::Processing(Box::new(error)))?
            .into_processed();
        if let Some(deeper) = rebuilt.take() {
            with_core.set_previous_context(deeper);
        }
        rebuilt = Some(finish(with_core));
    }
    if let Some(previous) = rebuilt {
        active.set_previous_context(previous);
    }
    Ok(active)
}
