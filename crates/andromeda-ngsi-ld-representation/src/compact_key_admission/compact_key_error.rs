//! The refusal of a key, or a null, a compact document cannot be written with,
//! located by the JSON Pointer of where it stands.

use andromeda_ngsi_ld_number::json_value::json_pointer::JsonPointer;
use andromeda_ngsi_ld_vocabulary::keyword;
use jsonld_syntax::Keyword;
use thiserror::Error;

/// A key, or a null, a compact document cannot be written with.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CompactKeyError {
    /// A key has the form of a JSON-LD keyword without being one (clause
    /// 4.6.4).
    #[error(
        "the key at {path} has the form of a JSON-LD keyword without being one; JSON-LD expansion drops such a key, so it could not be returned as written"
    )]
    KeywordFormKey {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A key inside an attribute is empty (clause 4.6.4).
    #[error("the key at {path} is empty; JSON-LD expansion turns it into the @vocab IRI itself, which compaction cannot return as an empty key")]
    EmptyKey {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A `type` inside an attribute is empty (clause 4.6.4).
    #[error("the type at {path} is empty; JSON-LD expansion turns it into the @vocab IRI itself, which compaction cannot return as an empty type")]
    EmptyType {
        /// Where the `type` member stands.
        path: JsonPointer,
    },
    /// A key of a node object stands for a keyword JSON-LD expansion drops
    /// from a node object (clause 4.6.4).
    #[error(
        "the key at {path} stands for the JSON-LD keyword {keyword}, which JSON-LD expansion drops from a node object; a node object keeps terms, IRIs and the keywords @id, @type, @graph, @included, @reverse, @index and @nest, so the member could not be returned as written"
    )]
    DroppedKeyword {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
        /// The keyword the key stands for.
        keyword: Keyword,
    },
    /// A key is a term the context maps to null (clause 4.6.4).
    #[error(
        "the key at {path} is a term the @context maps to null, which JSON-LD expansion drops with the value under it; a key is kept when its term maps to an IRI or a keyword, so the member could not be returned as written"
    )]
    NullMappedTerm {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// An entry of a language, index, identifier or type map holds no value
    /// expansion keeps (clause 4.6.4).
    #[error(
        "the map entry at {path} holds no value, only empty arrays or sets, which JSON-LD expansion drops from a language, index, identifier or type map together with its key; an entry is kept when it holds a value, so it could not be returned as written"
    )]
    EmptyMapEntry {
        /// Where the entry stands, its key last.
        path: JsonPointer,
    },
    /// The `@language` of a value object is `"@none"`, which is no language
    /// tag (clause 4.6.4).
    #[error(
        "the @language at {path} is \"{none}\", which names no language outside a language map and is no language tag; a string without a language is written without @language",
        none = keyword::NONE
    )]
    NoneLanguage {
        /// Where the key standing for `@language` stands, the key itself last.
        path: JsonPointer,
    },
    /// A key standing for `@index` beside `@set` (clause 4.6.4).
    #[error(
        "the key at {path} stands for the JSON-LD keyword @index beside @set, which JSON-LD expansion drops when it reads the set object as its values; an index is kept on a node, value or list object, so it could not be returned as written"
    )]
    DroppedSetIndex {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A member at the top level of a document stands for `@list` (clause
    /// 4.6.4).
    #[error(
        "the member at {path} stands for the JSON-LD keyword @list, which JSON-LD expansion drops at the top level of a document; a list is kept as the value of an attribute, so the member could not be returned as written"
    )]
    DroppedTopLevelList {
        /// Where the member stands, its name last.
        path: JsonPointer,
    },
    /// A JSON `null` stands inside a written value (clauses 4.5.0, 5.2.1 and
    /// 5.5.4).
    #[error(
        "the value at {path} is a JSON null, which JSON-LD expansion drops, so it could not be returned as written; a null value is written as the JSON literal {{\"{type_keyword}\": \"{json}\", \"{value}\": null}}, and a removal in a merge as the NGSI-LD Null",
        type_keyword = keyword::TYPE,
        json = keyword::JSON,
        value = keyword::VALUE
    )]
    NullValue {
        /// Where the null stands.
        path: JsonPointer,
    },
}

impl CompactKeyError {
    /// The same refusal located by `relocate`, for a walk handed one part of a
    /// document that reports from that part.
    #[must_use]
    pub fn relocated(self, relocate: impl FnOnce(&JsonPointer) -> JsonPointer) -> CompactKeyError {
        match self {
            CompactKeyError::KeywordFormKey { path } => CompactKeyError::KeywordFormKey { path: relocate(&path) },
            CompactKeyError::EmptyKey { path } => CompactKeyError::EmptyKey { path: relocate(&path) },
            CompactKeyError::EmptyType { path } => CompactKeyError::EmptyType { path: relocate(&path) },
            CompactKeyError::DroppedKeyword { path, keyword } => CompactKeyError::DroppedKeyword {
                path: relocate(&path),
                keyword,
            },
            CompactKeyError::NullMappedTerm { path } => CompactKeyError::NullMappedTerm { path: relocate(&path) },
            CompactKeyError::EmptyMapEntry { path } => CompactKeyError::EmptyMapEntry { path: relocate(&path) },
            CompactKeyError::NoneLanguage { path } => CompactKeyError::NoneLanguage { path: relocate(&path) },
            CompactKeyError::DroppedSetIndex { path } => CompactKeyError::DroppedSetIndex { path: relocate(&path) },
            CompactKeyError::DroppedTopLevelList { path } => CompactKeyError::DroppedTopLevelList { path: relocate(&path) },
            CompactKeyError::NullValue { path } => CompactKeyError::NullValue { path: relocate(&path) },
        }
    }
}
