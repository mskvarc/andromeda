//! The keys the walk writes keywords under, read once per context.
//!
//! A context may alias `@id`, `@type`, `@list` and `@none` (JSON-LD 1.1
//! section 4.1.3), and compaction writes each under the alias it selects for
//! it. Every node the walk writes needs the `@id` and `@type` keys, so they are
//! read once, as shared strings each node's keys point at.

use crate::{array_form::ArrayForm, compacted_key::CompactedKey};
use jsonld::{
    BlankIdBuf,
    Context,
    IriBuf,
    compaction::{Options as CompactionOptions, keyword_alias, types_as_array},
    rdfx::vocabulary,
    syntax::Keyword,
};
use std::sync::Arc;

/// The keys of the keywords the walk writes.
#[derive(Debug)]
pub(crate) struct KeywordKeys {
    /// The key of `@id`.
    id: Arc<str>,
    /// The key of `@type`.
    type_key: CompactedKey,
    /// The key of `@list`.
    list: Arc<str>,
    /// The key of `@none`.
    none: Arc<str>,
    /// How the `@type` values of a node are held.
    types_form: ArrayForm,
}

impl KeywordKeys {
    /// The keys `context` writes the keywords under.
    pub(crate) fn of(context: &Context<IriBuf, BlankIdBuf>, options: CompactionOptions) -> KeywordKeys {
        let key = |keyword| Arc::from(keyword_alias(vocabulary::no_vocabulary(), context, options, keyword));
        let type_key: Arc<str> = key(Keyword::Type);
        KeywordKeys {
            id: key(Keyword::Id),
            types_form: ArrayForm::from(types_as_array(context, &type_key, options)),
            type_key: CompactedKey::from(type_key),
            list: key(Keyword::List),
            none: key(Keyword::None),
        }
    }

    /// The key of `@id`.
    pub(crate) const fn id(&self) -> &Arc<str> {
        &self.id
    }

    /// The key of `@type`.
    pub(crate) const fn type_key(&self) -> &CompactedKey {
        &self.type_key
    }

    /// The key of `@list`.
    pub(crate) const fn list(&self) -> &Arc<str> {
        &self.list
    }

    /// The key of `@none`.
    pub(crate) const fn none(&self) -> &Arc<str> {
        &self.none
    }

    /// How the `@type` values of a node are held.
    pub(crate) const fn types_form(&self) -> ArrayForm {
        self.types_form
    }
}
