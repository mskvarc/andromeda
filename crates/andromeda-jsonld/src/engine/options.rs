//! The choices a caller makes about a JSON-LD operation.

use iri_rs::IriBuf;
use jsonld::{Options, compaction::Options as CompactionOptions};
use strum::Display;

/// How a compaction writes an identifier: an `@id` value or the value of an
/// `@id`-typed term, such as an Entity `id`, a Relationship `object`, a
/// `datasetId` or an `instanceId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display)]
pub enum IdentifierCompaction {
    /// As the URI it is. Tables 5.2.4-1 and 5.2.6-1 type these members
    /// "Valid URI", and a resource path names an entity by its URI under any
    /// `@context` (Table 6.5.2-1), so a response or a notification that a
    /// client reads without the `@context` carries the URIs themselves.
    Whole,
    /// As JSON-LD IRI compaction writes it, a compact IRI where a prefix term
    /// of the context begins it. Clause 4.3.6.6 compacts the payload of a
    /// request forwarded to a Context Source that way, and the Context Source
    /// expands it as any request body.
    CompactIri,
}

impl IdentifierCompaction {
    /// The options the processor compacts with under this choice.
    #[must_use]
    pub fn compaction_options(self) -> CompactionOptions {
        CompactionOptions {
            identifiers_as_compact_iris: match self {
                IdentifierCompaction::Whole => false,
                IdentifierCompaction::CompactIri => true,
            },
            ..Options::<IriBuf>::default().compaction_options()
        }
    }
}

/// Whether a compacted document keeps its `@context`.
///
/// A response body that names its context needs it kept; a value that is
/// about to be embedded in a larger document does not, and clause 5.5.7
/// would otherwise have it declared twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Display)]
pub enum ContextStripping {
    /// Remove `@context` from the compacted output.
    #[default]
    Strip,
    /// Keep `@context` in the compacted output.
    Keep,
}

/// Whether the engine may fetch a context it does not already hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
pub enum RemoteContextFetch {
    /// Fetch contexts over HTTP when they are not embedded or cached.
    Allow,
    /// Refuse every remote fetch.
    Deny,
}

impl From<bool> for RemoteContextFetch {
    /// `true` is [`Allow`](RemoteContextFetch::Allow), `false` is
    /// [`Deny`](RemoteContextFetch::Deny).
    fn from(allow: bool) -> RemoteContextFetch {
        if allow { RemoteContextFetch::Allow } else { RemoteContextFetch::Deny }
    }
}

/// How one compaction is performed.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompactOptions {
    /// Whether the compacted document keeps its `@context`.
    pub strip_context: ContextStripping,
}

#[cfg(test)]
mod tests {
    use crate::engine::options::{IdentifierCompaction, RemoteContextFetch};
    use iri_rs::IriBuf;
    use jsonld::{Options, compaction::Options as CompactionOptions};

    #[test]
    fn the_configuration_flag_maps_onto_the_two_fetch_policies() {
        pretty_assertions::assert_eq!(RemoteContextFetch::from(true), RemoteContextFetch::Allow);
        pretty_assertions::assert_eq!(RemoteContextFetch::from(false), RemoteContextFetch::Deny);
    }

    #[test]
    fn only_whole_identifiers_keep_identifiers_out_of_compact_iris_and_every_other_option_is_the_default() {
        let default = Options::<IriBuf>::default().compaction_options();

        let whole = IdentifierCompaction::Whole.compaction_options();
        let compact_iri = IdentifierCompaction::CompactIri.compaction_options();

        pretty_assertions::assert_eq!(whole.identifiers_as_compact_iris, false);
        pretty_assertions::assert_eq!(compact_iri, default);
        pretty_assertions::assert_eq!(
            whole,
            CompactionOptions {
                identifiers_as_compact_iris: false,
                ..default
            }
        );
    }
}
