//! The contexts the scoped `@context`s of one context's terms make of it, for
//! the walk to compact below such a term.
//!
//! A term definition may carry a context of its own (JSON-LD 1.1 section
//! 4.1.8): a property-scoped one is in force for a value compacted under the
//! term, a type-scoped one for the members of a node of that type, and each is
//! processed over the context it is met in (JSON-LD 1.1 API section 6.1.2).
//! Processing needs the loader, which the walk does not hold, so a walk that
//! meets a scoped context not yet processed asks for it here and leaves the
//! document; the compactor processes what was asked for and walks again. A
//! processed context is kept for the rest of the operation, so the documents
//! after the first walk through it at once.

use crate::{
    array_form::ArrayForm,
    compacted_type::CompactedType,
    selection::{KeyScope, SelectedTerm},
    term_context::{TermContext, confused},
    undecidable::Undecidable,
    value_rule::ValueRule,
};
use andromeda_jsonld::{
    engine::{compaction_context::ContextScope, context_compactor::ContextCompactor},
    error::JsonLdError,
};
use dashmap::{DashMap, DashSet};
use jsonld::{
    compaction::{compact_iri, values_as_array},
    rdfx::vocabulary::no_vocabulary,
};
use std::sync::Arc;

/// One scoped context of a term: the kind of term it is scoped to, and the
/// term.
type ScopeKey = (ContextScope, Arc<str>);

/// The scoped contexts of one context, processed or asked for.
#[derive(Debug, Default)]
pub(crate) struct ScopedContexts {
    /// The contexts processed so far.
    prepared: DashMap<ScopeKey, Arc<TermContext>>,
    /// The contexts a walk asked for that are not processed yet.
    wanted: DashSet<ScopeKey>,
}

impl ScopedContexts {
    /// The context the scoped context of `term` makes, as `scope` processes
    /// it, when it is processed; otherwise `None`, and the context is asked
    /// for.
    pub(crate) fn prepared_or_wanted(&self, scope: ContextScope, term: &str) -> Option<Arc<TermContext>> {
        let key = (scope, Arc::from(term));
        let prepared = self.prepared.get(&key).map(|context| Arc::clone(context.value()));
        if prepared.is_none() {
            self.wanted.insert(key);
        }
        prepared
    }

    /// The contexts asked for, no longer asked for once handed over.
    pub(crate) fn take_wanted(&self) -> Vec<(ContextScope, Arc<str>)> {
        let wanted: Vec<ScopeKey> = self.wanted.iter().map(|key| key.key().clone()).collect();
        for key in &wanted {
            self.wanted.remove(key);
        }
        wanted
    }

    /// Keep `context`, the scoped context of `term` as `scope` processes it.
    pub(crate) fn insert(&self, scope: ContextScope, term: Arc<str>, context: Arc<TermContext>) {
        self.prepared.insert((scope, term), context);
    }

    /// Every context processed so far.
    pub(crate) fn prepared(&self) -> Vec<Arc<TermContext>> {
        self.prepared.iter().map(|context| Arc::clone(context.value())).collect()
    }
}

impl TermContext {
    /// The context the scoped context of `term` makes of this one, processed
    /// as `scope` says; `None` when the term carries no scoped context.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnpreparedScope`] when the scoped context is
    /// not processed yet, having asked for it.
    pub(crate) fn scoped(&self, scope: ContextScope, term: &str) -> Result<Option<Arc<TermContext>>, Undecidable> {
        if !self.carries_scoped_context(term) {
            return Ok(None);
        }
        self.scopes.prepared_or_wanted(scope, term).map(Some).ok_or(Undecidable::UnpreparedScope)
    }

    /// Process every scoped context a walk asked for, of this context and of
    /// the scoped contexts processed below it, with `compactor`, which
    /// processed this one.
    ///
    /// # Errors
    ///
    /// Returns the failure of a scoped context that does not resolve or does
    /// not process.
    pub(crate) async fn prepare_wanted(&self, compactor: &ContextCompactor<'_>) -> Result<(), JsonLdError> {
        for (scope, term) in self.scopes.take_wanted() {
            if let Some(context) = compactor.scoped_context(&self.context, &term, scope).await? {
                self.scopes.insert(scope, term, Arc::new(TermContext::new(context, self.identifiers)));
            }
        }
        for scoped in self.scopes.prepared() {
            Box::pin(scoped.prepare_wanted(compactor)).await?;
        }
        Ok(())
    }

    /// `key`, selected in another context, read in this one: the container,
    /// the array form and the value rule its term has here, for a value
    /// compacted under it in this context.
    pub(crate) fn reselected(&self, key: &SelectedTerm) -> SelectedTerm {
        let container = self.container(key.key());
        let form = ArrayForm::from(values_as_array(container, key.key(), self.options.compact_arrays));
        SelectedTerm::new(
            key.key().clone(),
            container,
            form,
            ValueRule::of(self.context(), key.key()),
            self.key_scope(key.key()),
        )
    }

    /// What the `@type` value `name` compacts to when that is a term carrying
    /// a type-scoped context, with the term.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::ConfusedIri`] when the type is confused with a
    /// prefix, and [`Undecidable::TypeScopedContext`] when it compacts to no
    /// term.
    pub(crate) fn type_scope(&self, name: &str) -> Result<(CompactedType, Arc<str>), Undecidable> {
        self.names.with(name, |facts| {
            let term = compact_iri(no_vocabulary(), self.context(), facts.term(), true, false, self.options)
                .map_err(confused)?
                .ok_or(Undecidable::TypeScopedContext)?;
            Ok((CompactedType::checked(Arc::clone(&term)), term))
        })
    }

    /// Whether the term definition of `term` carries a scoped context.
    pub(super) fn carries_scoped_context(&self, term: &str) -> bool {
        self.context().get(term).is_some_and(|definition| definition.context().is_some())
    }

    /// Whether the values compacted under the key `key` are compacted in a
    /// scoped context of its term.
    pub(super) fn key_scope(&self, key: &str) -> KeyScope {
        if self.carries_scoped_context(key) {
            KeyScope::Scoped
        } else {
            KeyScope::Unscoped
        }
    }
}
