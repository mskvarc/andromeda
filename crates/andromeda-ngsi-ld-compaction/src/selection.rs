//! What term selection answers the walk: the key a property is written under,
//! or what an `@type` value compacts to.
//!
//! A selected key carries what the walk reads off the key's term definition
//! when it places a value under it. The container, the array form and what its
//! values compact to are functions of the key and the context, so they are
//! read once, when the key is selected, and travel with it (JSON-LD 1.1 API
//! section 6.1, the steps that add a compacted item under its key).

use crate::{array_form::ArrayForm, compacted_key::CompactedKey, compacted_type::CompactedType, undecidable::Undecidable, value_rule::ValueRule};
use jsonld::Container;

/// The key selected for a property and one shape of value: `None` when the
/// property is dropped, a refusal when the walk leaves the selection to the
/// processor.
pub(crate) type Selection = Result<Option<SelectedTerm>, Undecidable>;

/// What an `@type` value compacts to: `None` for a type IRI compaction
/// drops, a refusal when the walk leaves the node to the processor.
pub(crate) type TypeValue = Result<Option<CompactedType>, Undecidable>;

/// Whether the term a key is carries a scoped `@context`, in force for every
/// value compacted under the key (JSON-LD 1.1 API section 6.1.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyScope {
    /// The values are compacted in the context the key was selected in.
    Unscoped,
    /// The values are compacted in the context the term's scoped context
    /// makes of it.
    Scoped,
}

/// The key a property is written under for one shape of value.
#[derive(Clone, Debug)]
pub(crate) struct SelectedTerm {
    /// The key: the selected term, a compact IRI or the IRI itself, checked
    /// once as an attribute name.
    key: CompactedKey,
    /// The container mapping of the key's term definition, `@none` when the
    /// key is no term.
    container: Container,
    /// How the values written under the key are held.
    form: ArrayForm,
    /// What the values written under the key compact to.
    values: ValueRule,
    /// Whether the key's term carries a scoped context.
    scope: KeyScope,
}

impl SelectedTerm {
    /// The key `key`, whose term has `container`, holds its values as `form`
    /// says, compacts them as `values` says and in the context `scope` says.
    pub(crate) const fn new(key: CompactedKey, container: Container, form: ArrayForm, values: ValueRule, scope: KeyScope) -> SelectedTerm {
        SelectedTerm {
            key,
            container,
            form,
            values,
            scope,
        }
    }

    /// Whether the key's term carries a scoped context.
    pub(crate) const fn scope(&self) -> KeyScope {
        self.scope
    }

    /// What the values written under the key compact to.
    pub(crate) const fn values(&self) -> ValueRule {
        self.values
    }

    /// The key.
    pub(crate) const fn key(&self) -> &CompactedKey {
        &self.key
    }

    /// The container mapping of the key's term definition.
    pub(crate) const fn container(&self) -> Container {
        self.container
    }

    /// How the values written under the key are held.
    pub(crate) const fn form(&self) -> ArrayForm {
        self.form
    }
}
