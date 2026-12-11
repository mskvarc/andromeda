use crate::json_library::{
    forbidden::{BYTE_READER_OWNER, OWN_SOURCES, SONIC_PRIVATE_OWNER},
    json_library_violations,
    manifest::manifest_violations,
    source::source_violations,
};
use pretty_assertions::assert_eq;
use std::{
    env,
    fs,
    path::{Path, PathBuf},
    process,
};

const CRATE_MANIFEST: &str = "crates/andromeda-entity/Cargo.toml";

const TEST_SUITE_MANIFEST: &str = "tools/andromeda-test-suite/Cargo.toml";

const SOURCE: &str = "crates/andromeda-entity/src/lib.rs";

fn manifest(text: &str) -> Vec<String> {
    manifest_violations(CRATE_MANIFEST, text)
}

fn source(text: &str) -> Vec<String> {
    source_at(SOURCE, text)
}

fn source_at(path: &str, text: &str) -> Vec<String> {
    let syntax = syn::parse_file(text).unwrap_or_else(|error| panic!("fixture parses: {error}"));
    source_violations(path, text, &syntax)
}

fn is_clean(violations: &[String]) {
    assert_eq!(violations, [] as [String; 0]);
}

fn refuses_manifest_line(violations: &[String], line: usize, fragment: &str) {
    let prefix = format!("{CRATE_MANIFEST}:{line}: ");
    assert!(
        violations
            .iter()
            .any(|violation| violation.starts_with(&prefix) && violation.contains(fragment)),
        "no violation at line {line} containing {fragment:?} in {violations:#?}"
    );
}

fn refuses_any(violations: &[String], fragment: &str) {
    assert!(violations.iter().any(|violation| violation.contains(fragment)), "{violations:#?}");
}

#[test]
fn a_dependency_on_the_forbidden_library_is_refused_with_its_line() {
    let violations = manifest("[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1.0.0\"\nserde_json = \"1.0.0\"\n");
    assert_eq!(violations.len(), 1, "{violations:#?}");
    refuses_manifest_line(&violations, 6, "[dependencies] declares serde_json");
}

#[test]
fn a_dependency_on_the_forbidden_library_is_refused_in_every_table_kind() {
    for (table, name) in [
        ("[dev-dependencies]", "dev-dependencies"),
        ("[build-dependencies]", "build-dependencies"),
        ("[target.'cfg(unix)'.dependencies]", "target.cfg(unix).dependencies"),
        ("[target.'cfg(unix)'.dev-dependencies]", "target.cfg(unix).dev-dependencies"),
        ("[workspace.dependencies]", "workspace.dependencies"),
        ("[patch.crates-io]", "patch.crates-io"),
    ] {
        let violations = manifest(&format!("{table}\nserde_json = \"1.0.0\"\n"));
        refuses_manifest_line(&violations, 2, &format!("[{name}] declares serde_json"));
    }
}

#[test]
fn a_dependency_on_the_forbidden_library_is_refused_in_the_dotted_and_workspace_spellings() {
    refuses_manifest_line(&manifest("[dependencies.serde_json]\nversion = \"1.0.0\"\n"), 1, "declares serde_json");
    refuses_manifest_line(&manifest("[dependencies]\nserde_json.workspace = true\n"), 2, "declares serde_json");
    refuses_manifest_line(
        &manifest("[dependencies]\nserde_json = { version = \"1.0.0\", features = [\"raw_value\"] }\n"),
        2,
        "declares serde_json",
    );
}

#[test]
fn a_rename_of_the_forbidden_library_is_refused() {
    let violations = manifest("[dependencies]\njson = { package = \"serde_json\", version = \"1.0.0\" }\n");
    refuses_manifest_line(&violations, 2, "declares serde_json");
}

#[test]
fn a_manifest_that_declares_only_sonic_rs_is_clean() {
    is_clean(&manifest("[dependencies]\nserde = \"1.0.0\"\nsonic-rs = \"0.5.12\"\n"));
}

#[test]
fn the_json_feature_of_reqwest_is_refused_and_its_other_features_are_not() {
    refuses_manifest_line(
        &manifest("[dependencies]\nreqwest = { version = \"0.13.5\", features = [\"json\", \"stream\"] }\n"),
        2,
        "enables the json feature of reqwest",
    );
    is_clean(&manifest("[dependencies]\nreqwest = { version = \"0.13.5\", features = [\"stream\"] }\n"));
}

#[test]
fn the_json_feature_of_a_renamed_reqwest_is_refused() {
    let violations = manifest("[dependencies]\nhttp-client = { package = \"reqwest\", version = \"0.13.5\", features = [\"json\"] }\n");
    refuses_manifest_line(&violations, 2, "enables the json feature of reqwest");
}

#[test]
fn the_json_feature_of_sqlx_is_refused() {
    let violations = manifest("[dependencies]\nsqlx = { version = \"0.9.1\", default-features = false, features = [\"postgres\", \"json\"] }\n");
    refuses_manifest_line(&violations, 2, "enables the json feature of sqlx");
}

#[test]
fn sqlx_with_its_default_features_is_refused_because_they_enable_json() {
    refuses_manifest_line(
        &manifest("[dependencies]\nsqlx = { version = \"0.9.1\", features = [\"postgres\"] }\n"),
        2,
        "default features, which enable json",
    );
    refuses_manifest_line(&manifest("[dependencies]\nsqlx = \"0.9.1\"\n"), 2, "default features, which enable json");
}

#[test]
fn sqlx_without_its_default_features_and_without_json_is_clean() {
    is_clean(&manifest(
        "[dependencies]\nsqlx = { version = \"0.9.1\", default-features = false, features = [\"postgres\", \"runtime-tokio\"] }\n",
    ));
}

#[test]
fn the_serde_json_feature_of_bigdecimal_is_refused() {
    refuses_manifest_line(
        &manifest("[dependencies]\nbigdecimal = { version = \"0.4.11\", features = [\"serde-json\"] }\n"),
        2,
        "enables the serde-json feature of bigdecimal",
    );
    is_clean(&manifest("[dependencies]\nbigdecimal = { version = \"0.4.11\", features = [\"serde\"] }\n"));
}

#[test]
fn the_bridge_features_of_every_jsonld_crate_are_refused() {
    for name in ["jsonld", "jsonld-core", "jsonld-syntax"] {
        refuses_manifest_line(
            &manifest(&format!(
                "[dev-dependencies]\n{name} = {{ version = \"0.29.1\", features = [\"serde-json\"] }}\n"
            )),
            2,
            &format!("enables the serde-json feature of {name}"),
        );
        refuses_manifest_line(
            &manifest(&format!("[dependencies]\n{name} = {{ version = \"0.29.1\", features = [\"sonic-rs\"] }}\n")),
            2,
            &format!("enables the sonic-rs feature of {name}"),
        );
    }
    is_clean(&manifest(
        "[dependencies]\njsonld = { version = \"0.29.1\", features = [\"expandable-chrono\", \"serde\", \"vocab\"] }\n",
    ));
}

#[test]
fn a_sonic_rs_feature_is_refused_in_a_production_table() {
    for feature in ["sort_keys", "arbitrary_precision", "utf8_lossy", "sanitize"] {
        refuses_manifest_line(
            &manifest(&format!("[dependencies]\nsonic-rs = {{ version = \"0.5.12\", features = [\"{feature}\"] }}\n")),
            2,
            &format!("enables the {feature} feature of sonic-rs"),
        );
    }
    refuses_manifest_line(
        &manifest("[target.'cfg(unix)'.dependencies]\nsonic-rs = { version = \"0.5.12\", features = [\"sort_keys\"] }\n"),
        2,
        "enables the sort_keys feature of sonic-rs",
    );
}

#[test]
fn sort_keys_is_accepted_in_dev_dependencies_and_any_other_sonic_rs_feature_is_not() {
    is_clean(&manifest(
        "[dev-dependencies]\nsonic-rs = { version = \"0.5.12\", features = [\"sort_keys\"] }\n",
    ));
    refuses_manifest_line(
        &manifest("[dev-dependencies]\nsonic-rs = { version = \"0.5.12\", features = [\"sort_keys\", \"non_trailing_zero\"] }\n"),
        2,
        "enables the non_trailing_zero feature of sonic-rs",
    );
}

#[test]
fn every_table_of_the_test_suite_manifest_counts_as_test_only() {
    is_clean(&manifest_violations(
        TEST_SUITE_MANIFEST,
        "[dependencies]\nsonic-rs = { version = \"0.5.12\", features = [\"sort_keys\"] }\n",
    ));
    refuses_any(
        &manifest_violations(
            TEST_SUITE_MANIFEST,
            "[dependencies]\nsonic-rs = { version = \"0.5.12\", features = [\"sanitize\"] }\n",
        ),
        "enables the sanitize feature",
    );
}

#[test]
fn a_crate_feature_that_forwards_a_banned_feature_is_refused() {
    let text = "[features]\nwire = [\"reqwest/json\"]\nstore = [\"dep:sqlx\", \"sqlx?/json\"]\nplain = [\"reqwest/stream\"]\n\n[dependencies]\nreqwest = { version = \"0.13.5\", optional = true }\nsqlx = { version = \"0.9.1\", default-features = false, optional = true }\n";
    let violations = manifest(text);
    refuses_manifest_line(&violations, 2, "[features] wire enables the json feature of reqwest");
    refuses_manifest_line(&violations, 3, "[features] store enables the json feature of sqlx");
    assert_eq!(violations.len(), 2, "{violations:#?}");
}

#[test]
fn a_crate_feature_that_forwards_a_sonic_rs_feature_is_refused() {
    let text =
        "[features]\nsorted = [\"sonic-rs/sort_keys\"]\nplain = [\"dep:sonic-rs\"]\n\n[dependencies]\nsonic-rs = { version = \"0.5.12\", optional = true }\n";
    let violations = manifest(text);
    refuses_manifest_line(&violations, 2, "[features] sorted enables the sort_keys feature of sonic-rs");
    assert_eq!(violations.len(), 1, "{violations:#?}");
}

#[test]
fn a_manifest_that_does_not_parse_is_a_violation() {
    refuses_any(&manifest("[dependencies\n"), "does not parse as TOML");
}

#[test]
fn a_source_naming_the_forbidden_library_is_refused_with_its_line() {
    let violations = source("use std::fmt;\nuse serde_json::json;\n");
    assert_eq!(violations, vec![format!("{SOURCE}:2: names serde_json; JSON runs on sonic-rs")]);
}

#[test]
fn the_forbidden_library_is_refused_in_a_path_a_string_a_macro_and_a_comment() {
    for text in [
        "fn f() -> serde_json::Result<()> { Ok(()) }\n",
        "#[serde(with = \"serde_json::value\")]\nstruct S;\n",
        "fn f() { vec![serde_json::json!(1)]; }\n",
        "// the reader is serde_json\nfn f() {}\n",
        "/// Parses with `serde_json`.\nfn f() {}\n",
    ] {
        refuses_any(&source(text), "names serde_json");
    }
}

#[test]
fn the_canonical_json_crate_is_not_the_forbidden_library() {
    is_clean(&source(
        "use serde_json_canonicalizer::to_vec;\nfn f(v: &T) -> Vec<u8> { serde_json_canonicalizer::to_vec(v).unwrap_or_default() }\n",
    ));
    is_clean(&source("// RFC 8785 text comes from serde_json_canonicalizer\nfn f() {}\n"));
}

#[test]
fn a_line_naming_the_forbidden_library_beside_the_canonical_json_crate_is_still_refused() {
    let violations = source("fn f() -> Vec<u8> { serde_json_canonicalizer::to_vec(&serde_json::json!(1)).unwrap_or_default() }\n");
    assert_eq!(violations, vec![format!("{SOURCE}:1: names serde_json; JSON runs on sonic-rs")]);
}

#[test]
fn a_crate_that_only_resembles_the_canonical_json_crate_is_refused() {
    refuses_any(&source("use serde_json_path::JsonPath;\n"), "names serde_json");
    refuses_any(&source("use serde_json_canonicalizer_extra::to_vec;\n"), "names serde_json");
}

#[test]
fn the_canonical_json_crate_is_accepted_as_a_dependency_and_the_forbidden_library_beside_it_is_not() {
    is_clean(&manifest("[dependencies]\nserde_json_canonicalizer = \"0.3.2\"\n"));
    let violations = manifest("[dependencies]\nserde_json = \"1.0.0\"\nserde_json_canonicalizer = \"0.3.2\"\n");
    assert_eq!(violations.len(), 1, "{violations:#?}");
    refuses_manifest_line(&violations, 2, "declares serde_json");
}

#[test]
fn the_forbidden_library_is_refused_in_test_code_too() {
    let text = "fn f() {}\n#[cfg(test)]\nmod tests {\n    use serde_json::json;\n}\n";
    assert_eq!(source(text), vec![format!("{SOURCE}:4: names serde_json; JSON runs on sonic-rs")]);
}

#[test]
fn a_source_that_names_sonic_rs_only_is_clean() {
    is_clean(&source(
        "use sonic_rs::{JsonValueTrait, LazyValue};\nfn f(text: &str) -> Result<LazyValue<'_>, sonic_rs::Error> { sonic_rs::from_str(text) }\n",
    ));
}

#[test]
fn the_axum_json_wrapper_is_refused_in_every_spelling() {
    for text in [
        "use axum::Json;\n",
        "use axum::{Router, extract::Json};\n",
        "use axum::response::Json as Body;\nfn f(b: Body<u8>) {}\n",
        "fn f() { axum::Json(1); }\n",
        "fn f(b: axum::extract::Json<u8>) {}\n",
        "use axum::extract::*;\nfn f(Json(b): Json<u8>) {}\n",
        "use axum::response;\nfn f() { response::Json(1); }\n",
    ] {
        let violations = source(text);
        assert!(
            violations.iter().any(|violation| violation.contains("axum::") && violation.contains("Json")),
            "{text}\n{violations:#?}"
        );
    }
}

#[test]
fn the_axum_json_wrapper_is_refused_with_the_line_it_starts_on() {
    let violations = source("use axum::Router;\nfn f() {\n    axum::Json(1);\n}\n");
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(violations[0].starts_with(&format!("{SOURCE}:3: ")), "{violations:#?}");
}

#[test]
fn axum_without_the_json_wrapper_and_a_json_type_of_our_own_are_clean() {
    is_clean(&source(
        "use axum::{Router, extract::State, response::IntoResponse};\nfn f() -> Router { Router::new() }\n",
    ));
    is_clean(&source("use crate::body::Json;\nfn f(body: Json) {}\n"));
}

#[test]
fn the_sqlx_json_types_are_refused_in_every_spelling() {
    for text in [
        "fn f(v: sqlx::types::Json<u8>) {}\n",
        "use sqlx::types::{Json, Uuid};\n",
        "use sqlx::types::JsonValue;\n",
        "use sqlx::types::JsonRawValue as Raw;\nfn f(v: Raw) {}\n",
        "use sqlx::types::*;\nfn f(v: Json<u8>) {}\n",
        "fn f(v: sqlx_postgres::types::Json<u8>) {}\n",
        "fn f(v: sqlx_core::types::Json<u8>) {}\n",
    ] {
        let violations = source(text);
        assert!(violations.iter().any(|violation| violation.contains("types::Json")), "{text}\n{violations:#?}");
    }
}

#[test]
fn the_sqlx_types_that_are_not_json_are_clean() {
    is_clean(&source(
        "use sqlx::types::{Uuid, chrono::NaiveDate};\nuse sqlx::postgres::PgPool;\nfn f(id: Uuid, pool: PgPool) {}\n",
    ));
}

#[test]
fn a_wrapper_in_test_code_is_refused_too() {
    let violations = source("#[cfg(test)]\nmod tests {\n    use axum::Json;\n}\n");
    assert!(
        violations.iter().any(|violation| violation.starts_with(&format!("{SOURCE}:3: "))),
        "{violations:#?}"
    );
}

#[test]
fn the_private_member_names_of_sonic_rs_are_refused_outside_their_one_module() {
    for name in ["$sonic_rs::private::JsonNumber", "$sonic_rs::LazyValue", "$sonic::OwnedLv"] {
        let violations = source(&format!("const NAME: &str = \"{name}\";\n"));
        assert_eq!(violations.len(), 1, "{violations:#?}");
        assert!(
            violations[0].starts_with(&format!("{SOURCE}:1: spells the sonic-rs private member name")),
            "{violations:#?}"
        );
    }
}

#[test]
fn the_private_member_names_of_sonic_rs_are_accepted_in_their_one_module() {
    is_clean(&source_at(SONIC_PRIVATE_OWNER, "const NAME: &str = \"$sonic_rs::private::JsonNumber\";\n"));
}

#[test]
fn a_string_with_no_sonic_private_prefix_is_clean() {
    is_clean(&source("const NAME: &str = \"sonic_rs::private\";\nconst PRICE: &str = \"$sonic\";\n"));
}

#[test]
fn sonic_raw_number_is_refused_in_production_code_in_every_spelling() {
    for text in [
        "use sonic_rs::RawNumber;\nfn f(n: RawNumber) {}\n",
        "fn f(n: sonic_rs::RawNumber) {}\n",
        "use sonic_rs::RawNumber as Spelled;\nfn f(n: Spelled) {}\n",
        "use sonic_rs::{JsonValueTrait, RawNumber};\n",
        "use sonic_rs::*;\nfn f(n: RawNumber) {}\n",
        "fn f() { let n: Vec<sonic_rs::RawNumber> = sonic_rs::from_str(\"[1]\").unwrap(); }\n",
    ] {
        refuses_any(&source(text), "RawNumber");
    }
}

#[test]
fn sonic_raw_number_is_refused_with_the_line_it_starts_on() {
    let violations = source("fn f() {\n    let n: sonic_rs::RawNumber;\n}\n");
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(violations[0].starts_with(&format!("{SOURCE}:2: names sonic_rs::RawNumber")), "{violations:#?}");
}

#[test]
fn sonic_raw_number_is_accepted_in_test_code_in_every_place_tests_live() {
    let in_module = "#[cfg(test)]\nmod tests {\n    use sonic_rs::RawNumber;\n    fn f(n: RawNumber) {}\n}\n";
    is_clean(&source(in_module));
    let in_impl = "impl A {\n    #[cfg(test)]\n    fn f(n: sonic_rs::RawNumber) {}\n}\n";
    is_clean(&source(in_impl));
    let text = "use sonic_rs::RawNumber;\nfn f(n: RawNumber) {}\n";
    for path in [
        "crates/andromeda-entity/tests/read.rs",
        "crates/andromeda-entity/src/lib_tests.rs",
        "crates/andromeda-entity/src/tests.rs",
        "crates/andromeda-entity/build.rs",
        "tools/andromeda-test-suite/src/probe.rs",
    ] {
        is_clean(&source_at(path, text));
    }
}

#[test]
fn a_type_of_our_own_named_raw_number_is_not_the_sonic_one() {
    is_clean(&source("use crate::number::RawNumber;\nfn f(n: RawNumber) {}\n"));
}

#[test]
fn the_other_readers_of_sonic_rs_are_accepted_in_production_code() {
    is_clean(&source(
        "use sonic_rs::{Deserializer, LazyValue};\nfn f(text: &str) { let _ = Deserializer::from_str(text).use_rawnumber(); let _: LazyValue<'_>; }\n",
    ));
}

#[test]
fn a_decode_of_sonic_rs_from_bytes_or_a_reader_is_refused_in_production_code_in_every_spelling() {
    for text in [
        "fn f(b: &[u8]) { let _: Result<u8, _> = sonic_rs::from_slice(b); }\n",
        "use sonic_rs::from_slice;\nfn f(b: &[u8]) { let _: Result<u8, _> = from_slice(b); }\n",
        "use sonic_rs::from_slice as decode;\nfn f(b: &[u8]) { let _: Result<u8, _> = decode(b); }\n",
        "use sonic_rs::*;\nfn f(b: &[u8]) { let _: Result<u8, _> = from_slice(b); }\n",
        "fn f(b: &[u8]) { let _ = sonic_rs::from_slice::<u8>(b); }\n",
        "fn f(b: &[u8]) { let _ = sonic_rs::serde::from_slice::<u8>(b); }\n",
        "fn f(r: impl std::io::Read) { let _: Result<u8, _> = sonic_rs::from_reader(r); }\n",
        "fn f(b: &[u8]) { let _ = unsafe { sonic_rs::from_slice_unchecked::<u8>(b) }; }\n",
        "fn f(b: &[u8]) { let _ = sonic_rs::Deserializer::from_slice(b); }\n",
        "use sonic_rs::Deserializer;\nfn f(b: &[u8]) { let _ = Deserializer::from_slice(b); }\n",
        "use sonic_rs::Deserializer as Reader;\nfn f(b: &[u8]) { let _ = Reader::from_slice(b); }\n",
        "use sonic_rs::*;\nfn f(b: &[u8]) { let _ = Deserializer::from_slice(b); }\n",
        "fn f(b: &[u8]) { let _ = sonic_rs::Deserializer::<sonic_rs::reader::Read>::from_slice(b); }\n",
        "fn f(b: &[u8]) { let _ = sonic_rs::serde::Deserializer::from_slice(b); }\n",
        "use sonic_rs::serde::Deserializer;\nfn f(b: &[u8]) { let _ = Deserializer::from_slice(b); }\n",
        "use sonic_rs::Deserializer;\nfn f(r: impl std::io::Read) { let _ = Deserializer::from_reader(r); }\n",
        "fn f(r: impl std::io::Read) { let _ = sonic_rs::Deserializer::new(r); let _ = sonic_rs::Deserializer::from_reader(r); }\n",
    ] {
        let violations = source(text);
        assert!(
            violations.iter().any(|violation| violation.contains("decodes bytes")),
            "{text}\n{violations:#?}"
        );
    }
}

#[test]
fn a_byte_decode_is_refused_with_the_line_it_starts_on() {
    let violations = source("fn f(b: &[u8]) {\n    let _: Result<u8, _> = sonic_rs::from_slice(b);\n}\n");
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(violations[0].starts_with(&format!("{SOURCE}:2: names sonic_rs::from_slice")), "{violations:#?}");
}

#[test]
fn decoding_from_text_is_accepted_in_production_code() {
    is_clean(&source(
        "use sonic_rs::Deserializer;\nfn f(t: &str) {\n    let _: Result<u8, _> = sonic_rs::from_str(t);\n    let _ = Deserializer::from_str(t);\n    let _ = Deserializer::from_json(t);\n}\n",
    ));
    is_clean(&source(
        "use other::Deserializer;\nfn from_slice() {}\nfn f(b: &[u8]) { let _ = Deserializer::from_slice(b); from_slice(); let _ = other::from_reader(b); }\n",
    ));
    is_clean(&source(
        "use andromeda_ngsi_ld_number::json_value::json_text::json_text;\nfn f(b: &[u8]) { let _ = json_text(b); }\n",
    ));
}

#[test]
fn decoding_from_bytes_is_accepted_in_test_code() {
    let text = "use sonic_rs::{Deserializer, from_slice};\nfn f(b: &[u8]) { let _: Result<u8, _> = from_slice(b); let _ = Deserializer::from_slice(b); }\n";
    is_clean(&source_at("crates/andromeda-entity/tests/read.rs", text));
    is_clean(&source_at("crates/andromeda-entity/src/read_tests.rs", text));
    is_clean(&source_at("tools/andromeda-test-suite/src/probe.rs", text));
    is_clean(&source(
        "#[cfg(test)]\nmod tests {\n    fn f(b: &[u8]) { let _: Result<u8, _> = sonic_rs::from_slice(b); }\n}\n",
    ));
}

#[test]
fn the_byte_decode_owner_may_call_the_from_slice_function_and_nothing_else() {
    let call = "fn f(b: &[u8]) { let _ = sonic_rs::from_slice::<sonic_rs::IgnoredAny>(b); }\n";
    is_clean(&source_at(BYTE_READER_OWNER, call));
    for text in [
        "fn f(b: &[u8]) { let _ = sonic_rs::Deserializer::from_slice(b); }\n",
        "fn f(r: impl std::io::Read) { let _: Result<u8, _> = sonic_rs::from_reader(r); }\n",
        "fn f(b: &[u8]) { let _ = unsafe { sonic_rs::from_slice_unchecked::<u8>(b) }; }\n",
    ] {
        refuses_any(&source_at(BYTE_READER_OWNER, text), "decodes bytes");
    }
}

#[test]
fn the_byte_decode_exemption_extends_to_no_other_file() {
    let call = "fn f(b: &[u8]) { let _ = sonic_rs::from_slice::<sonic_rs::IgnoredAny>(b); }\n";
    for path in [
        "crates/andromeda-ngsi-ld-number/src/json_value/json_tokens.rs",
        "crates/andromeda-ngsi-ld-number/src/json_value/json_text_other.rs",
        "crates/andromeda-entity/src/json_value/json_text.rs",
        SOURCE,
    ] {
        refuses_any(&source_at(path, call), "decodes bytes");
    }
}

fn scratch_workspace(name: &str) -> PathBuf {
    let root = env::temp_dir().join(format!("andromeda-json-library-{}-{name}", process::id()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_workspace_is_read_through_its_manifests_and_sources_and_skips_the_gates_own_directory() {
    let root = scratch_workspace("workspace");
    write(&root, "Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    write(&root, "crates/andromeda-entity/Cargo.toml", "[dependencies]\nserde_json = \"1.0.0\"\n");
    write(&root, "crates/andromeda-entity/src/lib.rs", "use axum::Json;\n");
    write(&root, "crates/andromeda-entity/tests/read.rs", "fn f() { serde_json::json!(1); }\n");
    write(&root, &format!("{OWN_SOURCES}forbidden.rs"), "const NAME: &str = \"serde_json\";\n");
    assert_eq!(
        json_library_violations(root.to_str().unwrap()),
        vec![
            "crates/andromeda-entity/Cargo.toml:2: [dependencies] declares serde_json; JSON runs on sonic-rs".to_owned(),
            "crates/andromeda-entity/src/lib.rs:1: imports axum::Json, which runs the forbidden library inside; use the broker's own JSON body or column type"
                .to_owned(),
            "crates/andromeda-entity/tests/read.rs:1: names serde_json; JSON runs on sonic-rs".to_owned(),
        ]
    );
}

#[test]
fn a_workspace_on_sonic_rs_alone_has_no_violation() {
    let root = scratch_workspace("clean");
    write(&root, "Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    write(&root, "crates/andromeda-entity/Cargo.toml", "[dependencies]\nsonic-rs = \"0.5.12\"\n");
    write(
        &root,
        "crates/andromeda-entity/src/lib.rs",
        "fn f(text: &str) -> Result<sonic_rs::LazyValue<'_>, sonic_rs::Error> { sonic_rs::from_str(text) }\n",
    );
    assert_eq!(json_library_violations(root.to_str().unwrap()), Vec::<String>::new());
}
