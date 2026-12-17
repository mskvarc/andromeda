//! Reading one Rust source or manifest for a library one lexicon module owns.
//!
//! `xsd-rs` reads the lexical spaces of the XSD datatypes, whose `dateTime`,
//! `date` and `time` admit zone offsets and any fractional width. It is the
//! reader of a literal declared as an XSD datatype and of nothing else, so only
//! the lexicon's datatype module names it: an NGSI-LD time value read through it
//! would admit what clause 4.6.3 refuses.
//!
//! `tempora` reads ISO 8601 durations into exact components. Only the
//! lexicon's duration module names it, so every NGSI-LD duration member is
//! held as the same months, days and microseconds, under one carry and one
//! set of bounds.

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::File;
use toml_edit::{DocumentMut, Item};

/// The dependency tables a manifest may declare a library in.
const DEPENDENCY_TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// A library only one module of the workspace may name.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConfinedLibrary {
    /// The library's crate name in code.
    pub(crate) crate_name: &'static str,
    /// The library's package name in a manifest.
    pub(crate) package: &'static str,
    /// What the library is, for a finding.
    pub(crate) description: &'static str,
    /// The workspace-relative directory of the one module that names it.
    pub(crate) owner: &'static str,
    /// What the owning module is, for a finding.
    pub(crate) owner_description: &'static str,
    /// The manifest of the crate holding [`ConfinedLibrary::owner`].
    pub(crate) owner_manifest: &'static str,
}

/// Every confined library and its owner.
pub(crate) const CONFINED_LIBRARIES: [ConfinedLibrary; 2] = [
    ConfinedLibrary {
        crate_name: "xsd_rs",
        package: "xsd-rs",
        description: "the XSD datatype library",
        owner: "crates/andromeda-ngsi-ld-lexicon/src/datatype/",
        owner_description: "the lexicon's datatype module",
        owner_manifest: "crates/andromeda-ngsi-ld-lexicon/Cargo.toml",
    },
    ConfinedLibrary {
        crate_name: "tempora",
        package: "tempora",
        description: "the ISO 8601 duration library",
        owner: "crates/andromeda-ngsi-ld-lexicon/src/duration/",
        owner_description: "the lexicon's duration module",
        owner_manifest: "crates/andromeda-ngsi-ld-lexicon/Cargo.toml",
    },
];

impl ConfinedLibrary {
    /// The line of every name of the library in `file`.
    pub(crate) fn names(&self, file: &File) -> Vec<usize> {
        let mut lines = Vec::new();
        self.read_tokens(file.to_token_stream(), &mut lines);
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// Read one token stream, descending into every group.
    fn read_tokens(&self, stream: TokenStream, lines: &mut Vec<usize>) {
        for token in stream {
            match token {
                TokenTree::Group(group) => self.read_tokens(group.stream(), lines),
                TokenTree::Ident(ident) if ident == self.crate_name => lines.push(ident.span().start().line),
                TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }

    /// The finding for a source naming the library outside its owner.
    pub(crate) fn name_finding(&self) -> String {
        format!("names {} outside {}", self.description, self.owner_description)
    }

    /// One finding per dependency table of `manifest` that declares the
    /// library.
    pub(crate) fn dependency_findings(&self, manifest: &str) -> Vec<String> {
        let Ok(document) = manifest.parse::<DocumentMut>() else {
            return Vec::new();
        };
        DEPENDENCY_TABLES
            .into_iter()
            .filter(|table| {
                [document.get(table), document.get("workspace").and_then(|workspace| workspace.get(table))]
                    .into_iter()
                    .flatten()
                    .filter_map(Item::as_table_like)
                    .any(|dependencies| dependencies.contains_key(self.package))
            })
            .map(|table| format!("[{table}] depends on `{}`, which only {} reads", self.package, self.owner_description))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::time_handling::confined_library::CONFINED_LIBRARIES;

    #[test]
    fn a_name_of_a_confined_library_is_found_in_code_and_in_macros() {
        let [xsd, tempora] = CONFINED_LIBRARIES;
        let file = syn::parse_file("use xsd_rs::Datatype;\nfn f() { assert!(xsd_rs::Datatype::from_iri(&iri).is_some()); }").expect("a source");
        pretty_assertions::assert_eq!(xsd.names(&file), vec![1, 2]);
        pretty_assertions::assert_eq!(tempora.names(&file), Vec::<usize>::new());
        let duration = syn::parse_file("fn f() -> tempora::iso::Duration { \"PT1H\".parse().unwrap() }").expect("a source");
        pretty_assertions::assert_eq!(tempora.names(&duration), vec![1]);
        let clean = syn::parse_file("fn f() { let xsd = 1; let duration = 2; }").expect("a source");
        pretty_assertions::assert_eq!(xsd.names(&clean), Vec::<usize>::new());
        pretty_assertions::assert_eq!(tempora.names(&clean), Vec::<usize>::new());
    }

    #[test]
    fn a_dependency_on_a_confined_library_is_a_finding() {
        let [xsd, tempora] = CONFINED_LIBRARIES;
        pretty_assertions::assert_eq!(xsd.dependency_findings("[dependencies]\nxsd-rs = \"0.10.0\"\n").len(), 1);
        pretty_assertions::assert_eq!(
            tempora.dependency_findings("[dev-dependencies]\ntempora = \"0.1.0\"\n"),
            vec!["[dev-dependencies] depends on `tempora`, which only the lexicon's duration module reads".to_owned()]
        );
        pretty_assertions::assert_eq!(xsd.dependency_findings("[dependencies]\nchrono = \"0.4.45\"\n").len(), 0);
        pretty_assertions::assert_eq!(tempora.dependency_findings("[dependencies]\nchrono = \"0.4.45\"\n").len(), 0);
    }
}
