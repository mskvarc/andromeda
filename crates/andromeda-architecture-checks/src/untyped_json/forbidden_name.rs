//! Which paths name an untyped JSON tree, and where the processor's own tree
//! may still be named.

/// The JSON processor's working tree is admitted only below these sources: the
/// engine that hands documents to the JSON-LD processor, and the crate that
/// holds a JSON literal as text and parses it transiently for the few tree
/// operations a literal needs.
const PROCESSOR_TREE_OWNERS: [&str; 2] = ["crates/andromeda-jsonld/src/engine/", "crates/andromeda-json-literal/"];

/// The TOML tree is admitted only in the one configuration value that holds
/// operator data the broker passes on verbatim and never interprets.
const TOML_TREE_OWNERS: [&str; 1] = ["crates/andromeda-configuration/src/schema/source_extras.rs"];

/// The members of `sonic_rs` (and of its `value` module) that build, hold,
/// convert or own an untyped tree: its DOM (`Value`, `ValueRef`, `Object`,
/// `Array`), the macro and conversions that build or read it, the schema-driven
/// reader that yields it, and the owned lazy value that holds a parsed fragment.
const SONIC_RS_TREE_MEMBERS: [&str; 10] = [
    "Value",
    "ValueRef",
    "Object",
    "Array",
    "json",
    "to_value",
    "from_value",
    "get_by_schema",
    "OwnedLazyValue",
    "to_lazyvalue",
];

/// The tree a forbidden name belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UntypedTree {
    /// `sonic_rs::Value` and the functions and macro that build or convert it.
    SonicRs,
    /// The JSON processor's `jstrict` tree, re-exported as `jsonld_syntax::Value`
    /// and again as `jsonld::syntax::Value`.
    Processor,
    /// The `toml` crate's own tree: `toml::Value`, `toml::Table` and its map.
    Toml,
}

impl UntypedTree {
    /// Whether a source at `path` may name this tree.
    pub(crate) fn admitted_in(self, path: &str) -> bool {
        match self {
            UntypedTree::SonicRs => false,
            UntypedTree::Processor => PROCESSOR_TREE_OWNERS.iter().any(|owner| path.starts_with(owner)),
            UntypedTree::Toml => TOML_TREE_OWNERS.contains(&path),
        }
    }
}

/// The tree a fully qualified path names, if it names one.
///
/// `segments` is the whole path as written, so `sonic_rs::Value::new` matches
/// through its `Value` segment, while `sonic_rs::LazyValue` and
/// `sonic_rs::RawNumber` (text, not a tree) do not match.
pub(crate) fn untyped_tree_of(segments: &[String]) -> Option<UntypedTree> {
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    match segments.as_slice() {
        ["sonic_rs", member, ..] | ["sonic_rs", "value", member, ..] if SONIC_RS_TREE_MEMBERS.contains(member) => Some(UntypedTree::SonicRs),
        ["jstrict", ..] | ["jsonld_syntax", "Value", ..] | ["jsonld", "syntax", "Value", ..] => Some(UntypedTree::Processor),
        ["toml", "Value" | "Table" | "value" | "map", ..] => Some(UntypedTree::Toml),
        _ => None,
    }
}

/// Whether a path's last segment is the `json!` macro, which a source names
/// only as a macro call.
pub(crate) fn names_the_json_macro(segments: &[String]) -> bool {
    segments.last().is_some_and(|last| last == "json")
}
