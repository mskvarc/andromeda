//! The names the gate refuses. This directory is the one place in the
//! workspace that spells the library every other source and manifest must not
//! name, which is why the gate's own sources are never scanned.

/// Workspace-relative prefix of the gate's own sources.
pub(super) const OWN_SOURCES: &str = "crates/andromeda-architecture-checks/src/json_library/";

/// The JSON library the workspace does not use; every JSON path runs on sonic-rs.
pub(crate) const FORBIDDEN_LIBRARY: &str = "serde_json";

/// The crates whose names begin with the forbidden library's but which are not it: RFC 8785 canonical JSON text,
/// whose exact bytes persisted identifiers depend on. Each is named exactly, so a crate that only resembles one is
/// still refused.
pub(super) const NAMESAKE_CRATES: [&str; 1] = ["serde_json_canonicalizer"];

/// The JSON library the workspace uses.
pub(super) const SONIC_RS: &str = "sonic-rs";

/// The only features of sonic-rs a test-only manifest table may enable: the
/// sorted object order a constructed test value serializes in. A production
/// table enables none, because every other feature changes what a production
/// path reads or writes.
pub(super) const SONIC_RS_TEST_FEATURES: [&str; 1] = ["sort_keys"];

/// The manifest of the black-box test suite, every table of which counts as
/// test-only.
pub(super) const TEST_SUITE_MANIFEST: &str = "tools/andromeda-test-suite/Cargo.toml";

/// The prefixes sonic-rs gives the member names its raw-value protocol passes
/// through serde. A source naming one speaks that protocol by hand.
pub(super) const SONIC_PRIVATE_PREFIXES: [&str; 2] = ["$sonic_rs::", "$sonic::"];

/// The one source that may spell sonic-rs's private member names.
pub(super) const SONIC_PRIVATE_OWNER: &str = "crates/andromeda-ngsi-ld-number/src/json_value/reader_tokens.rs";

/// Which dependencies a [`FeatureBan`] holds for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Crates {
    /// The dependency with exactly this crate name.
    Named(&'static str),
    /// Every dependency whose crate name starts with this prefix.
    Prefixed(&'static str),
}

impl Crates {
    /// Whether the dependency with crate name `name` is one of these.
    pub(super) fn include(self, name: &str) -> bool {
        match self {
            Crates::Named(exact) => name == exact,
            Crates::Prefixed(prefix) => name.starts_with(prefix),
        }
    }
}

/// A feature a dependency must not enable, and why.
#[derive(Clone, Copy, Debug)]
pub(super) struct FeatureBan {
    /// The dependencies the ban holds for.
    pub(super) crates: Crates,
    /// The feature name.
    pub(super) feature: &'static str,
    /// What the feature brings in.
    pub(super) reason: &'static str,
}

/// Every feature a workspace dependency must not enable.
pub(super) const FEATURE_BANS: [FeatureBan; 5] = [
    FeatureBan {
        crates: Crates::Named("reqwest"),
        feature: "json",
        reason: "it decodes with the forbidden library; read the body bytes and decode them with sonic-rs",
    },
    FeatureBan {
        crates: Crates::Named("sqlx"),
        feature: "json",
        reason: "its Json column types run the forbidden library; read and bind the column text",
    },
    FeatureBan {
        crates: Crates::Named("bigdecimal"),
        feature: "serde-json",
        reason: "it reads numbers through the forbidden library",
    },
    FeatureBan {
        crates: Crates::Prefixed("jsonld"),
        feature: "serde-json",
        reason: "it bridges the processor's tree to the forbidden library",
    },
    FeatureBan {
        crates: Crates::Prefixed("jsonld"),
        feature: "sonic-rs",
        reason: "the processor keeps its own tree; no bridge to a second one",
    },
];

/// The crates whose `default-features` must be switched off, because their
/// defaults enable a banned feature: sqlx turns `json` on by default.
pub(super) const CRATES_WITH_BANNED_DEFAULTS: [&str; 1] = ["sqlx"];

/// Path prefixes, after import resolution, of the HTTP and database JSON
/// wrappers that run the forbidden library inside.
pub(super) const WRAPPER_PREFIXES: [&[&str]; 3] = [&["axum", "Json"], &["axum", "extract", "Json"], &["axum", "response", "Json"]];

/// The crates that root the sqlx type paths.
pub(super) const SQLX_ROOTS: [&str; 3] = ["sqlx", "sqlx_core", "sqlx_postgres"];

/// The name of the type that reads a number from a quoted string as well as a
/// bare one, which client JSON must not.
pub(super) const RAW_NUMBER: &str = "RawNumber";

/// Whether a resolved path names sonic-rs's `RawNumber`.
pub(super) fn names_the_raw_number(segments: &[String]) -> bool {
    segments.first().is_some_and(|root| root == "sonic_rs") && segments.iter().any(|segment| segment == RAW_NUMBER)
}

/// The functions and constructors that decode sonic-rs from bytes or from a reader. The parser hands a skipped or
/// raw string over before the UTF-8 of the whole text is checked, which is undefined behaviour in a release build, so
/// production code decodes only from text that is already valid UTF-8.
const BYTE_READERS: [&str; 3] = ["from_slice", "from_slice_unchecked", "from_reader"];

/// The one source that may call the `sonic_rs::from_slice` function: the cold failure branch of `json_text` skips the
/// text without lending any of it, which is how sonic-rs's own positioned UTF-8 error is obtained.
pub(super) const BYTE_READER_OWNER: &str = "crates/andromeda-ngsi-ld-number/src/json_value/json_text.rs";

/// Whether a resolved path is the `sonic_rs::from_slice` function itself, not a `Deserializer` constructor or an
/// unchecked variant.
pub(super) fn names_the_from_slice_function(segments: &[String]) -> bool {
    names_a_byte_reader(segments) && segments.last().is_some_and(|last| last == "from_slice") && !segments.iter().any(|segment| segment == "Deserializer")
}

/// Whether a resolved path names a sonic-rs function or `Deserializer` constructor that decodes from bytes or from
/// a reader.
pub(super) fn names_a_byte_reader(segments: &[String]) -> bool {
    segments.first().is_some_and(|root| root == "sonic_rs") && segments.last().is_some_and(|last| BYTE_READERS.contains(&last.as_str()))
}

/// Whether a resolved path names an axum or sqlx JSON wrapper.
pub(super) fn names_a_json_wrapper(segments: &[String]) -> bool {
    let path: Vec<&str> = segments.iter().map(String::as_str).collect();
    WRAPPER_PREFIXES.iter().any(|prefix| path.starts_with(prefix)) || names_a_sqlx_json_type(&path)
}

/// Whether a resolved path reaches `Json`, `JsonValue`, `JsonRawValue` or the
/// `json` module below sqlx's `types`.
fn names_a_sqlx_json_type(path: &[&str]) -> bool {
    path.first().is_some_and(|root| SQLX_ROOTS.contains(root))
        && path
            .iter()
            .position(|segment| *segment == "types")
            .and_then(|position| path.get(position + 1))
            .is_some_and(|member| *member == "json" || member.starts_with("Json"))
}
