//! What term selection answers the walk: the key a property is written under,
//! or what an `@type` value compacts to.
//!
//! A selected key carries what the walk reads off the key's term definition
//! when it places a value under it. The container and the array form are
//! functions of the key and the context, so they are read once, when the key
//! is selected, and travel with it (JSON-LD 1.1 API section 6.1, the steps
//! that add a compacted item under its key).

use crate::{array_form::ArrayForm, undecidable::Undecidable};
use jsonld::Container;
use std::sync::Arc;

/// The key selected for a property and one shape of value: `None` when the
/// property is dropped, a refusal when the walk leaves the selection to the
/// processor.
pub(crate) type Selection = Result<Option<SelectedTerm>, Undecidable>;

/// What an `@type` value compacts to: `None` for a type IRI compaction
/// drops, a refusal when the walk leaves the node to the processor.
pub(crate) type TypeValue = Result<Option<Arc<str>>, Undecidable>;

/// The key a property is written under for one shape of value.
#[derive(Clone, Debug)]
pub(crate) struct SelectedTerm {
    /// The key: the selected term, a compact IRI or the IRI itself.
    key: Arc<str>,
    /// The container mapping of the key's term definition, `@none` when the
    /// key is no term.
    container: Container,
    /// How the values written under the key are held.
    form: ArrayForm,
}

impl SelectedTerm {
    /// The key `key`, whose term has `container` and holds its values as
    /// `form` says.
    pub(crate) const fn new(key: Arc<str>, container: Container, form: ArrayForm) -> SelectedTerm {
        SelectedTerm { key, container, form }
    }

    /// The key.
    pub(crate) const fn key(&self) -> &Arc<str> {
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
