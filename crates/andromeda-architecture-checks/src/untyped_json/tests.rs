use crate::untyped_json::{
    UntypedJsonSite,
    module_imports::{ModuleImports, ModulePosition},
    source_sites,
    violation_report,
};
use pretty_assertions::assert_eq;

/// A production source outside every owner of the processor tree.
const OUTSIDE: &str = "crates/andromeda-notification/src/x.rs";

fn reports(path: &str, source: &str) -> Vec<String> {
    let syntax = parsed(source);
    source_sites(path, &syntax, &ModuleImports::default(), ModulePosition::of(path).as_ref())
        .iter()
        .map(UntypedJsonSite::report)
        .collect()
}

fn parsed(source: &str) -> syn::File {
    syn::parse_file(source).unwrap_or_else(|error| panic!("fixture parses: {error}"))
}

/// The reports of `child` once the imports of every `(path, source)` module are settled.
fn reports_beside(modules: &[(&str, &str)], child: &str) -> Vec<String> {
    let parsed_modules: Vec<(&str, syn::File)> = modules.iter().map(|(path, source)| (*path, parsed(source))).collect();
    let positioned: Vec<_> = parsed_modules.iter().map(|(path, syntax)| (ModulePosition::of(path), syntax)).collect();
    let imports = ModuleImports::settle(&positioned);
    let (_, syntax) = parsed_modules
        .iter()
        .find(|(path, _)| *path == child)
        .unwrap_or_else(|| panic!("{child} is among the modules"));
    source_sites(child, syntax, &imports, ModulePosition::of(child).as_ref())
        .iter()
        .map(UntypedJsonSite::report)
        .collect()
}

fn site(path: &str, line: usize) -> UntypedJsonSite {
    UntypedJsonSite {
        path: path.to_owned(),
        line,
        subject: "sonic_rs::Value".to_owned(),
    }
}

#[test]
fn a_value_in_production_code_is_reported() {
    let source = "struct Body {\n    payload: sonic_rs::Value,\n}\n";
    assert_eq!(reports(OUTSIDE, source), vec![format!("{OUTSIDE}:2: sonic_rs::Value")]);
}

#[test]
fn a_value_in_a_test_module_is_allowed() {
    let source = "#[cfg(test)]\nmod tests {\n    use sonic_rs::{Value, json};\n    fn fixture() -> Value { json!({}) }\n}\n";
    assert_eq!(reports(OUTSIDE, source), Vec::<String>::new());
}

#[test]
fn a_test_only_impl_member_is_allowed() {
    let source = "impl Body {\n    #[cfg(test)]\n    fn fixture() -> sonic_rs::Value { todo!() }\n}\n";
    assert_eq!(reports(OUTSIDE, source), Vec::<String>::new());
}

#[test]
fn an_imported_value_counts_at_the_import_and_at_every_use() {
    let source = "use sonic_rs::{Object, Value};\nfn f(map: Object) -> Value {\n    Value::from(map)\n}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![
            format!("{OUTSIDE}:1: sonic_rs::Object"),
            format!("{OUTSIDE}:1: sonic_rs::Value"),
            format!("{OUTSIDE}:2: Object"),
            format!("{OUTSIDE}:2: Value"),
            format!("{OUTSIDE}:3: Value::from"),
        ]
    );
}

#[test]
fn a_renamed_import_counts_under_its_local_name() {
    let source = "use sonic_rs::Value as JsonValue;\nfn f() -> JsonValue { todo!() }\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![format!("{OUTSIDE}:1: sonic_rs::Value"), format!("{OUTSIDE}:2: JsonValue")]
    );
}

#[test]
fn the_json_macro_counts_inside_another_macro() {
    let source = "use sonic_rs::json;\nfn f() -> Vec<B> {\n    let json = 1;\n    vec![json!({ \"a\": json })]\n}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![format!("{OUTSIDE}:1: sonic_rs::json"), format!("{OUTSIDE}:4: json")]
    );
}

#[test]
fn tree_conversions_count_and_text_forms_do_not() {
    let source = "fn f(v: &T) -> R {\n    let raw: sonic_rs::LazyValue<'_> = sonic_rs::from_slice(v)?;\n    let tree = sonic_rs::to_value(v)?;\n    sonic_rs::from_slice(b\"1\")\n}\n";
    assert_eq!(reports(OUTSIDE, source), vec![format!("{OUTSIDE}:3: sonic_rs::to_value")]);
}

#[test]
fn a_tree_named_through_the_value_module_counts() {
    let source = "fn f(map: sonic_rs::value::Object) -> sonic_rs::value::Value { todo!() }\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![format!("{OUTSIDE}:1: sonic_rs::value::Object"), format!("{OUTSIDE}:1: sonic_rs::value::Value")]
    );
}

#[test]
fn every_member_that_builds_or_owns_a_tree_counts() {
    let source = "fn f(a: sonic_rs::ValueRef<'_>, b: sonic_rs::Array, c: sonic_rs::OwnedLazyValue) {\n    let d = sonic_rs::to_lazyvalue(&1);\n    let e = sonic_rs::get_by_schema(j, s);\n    let g = sonic_rs::from_value(&v);\n}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![
            format!("{OUTSIDE}:1: sonic_rs::ValueRef"),
            format!("{OUTSIDE}:1: sonic_rs::Array"),
            format!("{OUTSIDE}:1: sonic_rs::OwnedLazyValue"),
            format!("{OUTSIDE}:2: sonic_rs::to_lazyvalue"),
            format!("{OUTSIDE}:3: sonic_rs::get_by_schema"),
            format!("{OUTSIDE}:4: sonic_rs::from_value"),
        ]
    );
}

#[test]
fn text_and_streaming_names_of_sonic_are_not_a_tree() {
    let source = "use sonic_rs::{Deserializer, JsonValueTrait, LazyValue, RawNumber};\nfn f(text: &str) -> Result<(), sonic_rs::Error> {\n    let lazy: LazyValue<'_> = sonic_rs::from_str(text)?;\n    let number: RawNumber = sonic_rs::from_str(text)?;\n    let _ = sonic_rs::to_string(&1)?;\n    Deserializer::from_str(text).end()\n}\n";
    assert_eq!(reports(OUTSIDE, source), Vec::<String>::new());
}

#[test]
fn a_tree_named_through_the_value_module_after_a_nested_path_counts() {
    let source = "fn f(v: sonic_rs::value::OwnedLazyValue) {\n    sonic_rs::value::to_value(&v);\n}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![
            format!("{OUTSIDE}:1: sonic_rs::value::OwnedLazyValue"),
            format!("{OUTSIDE}:2: sonic_rs::value::to_value")
        ]
    );
}

#[test]
fn a_field_or_method_with_a_tree_name_is_not_counted() {
    let source = "use sonic_rs::Value;\nfn f(body: &B) -> u8 {\n    body.Value.json()\n}\n";
    assert_eq!(reports(OUTSIDE, source), vec![format!("{OUTSIDE}:1: sonic_rs::Value")]);
}

#[test]
fn a_nested_import_counts_once() {
    let source = "fn f() {\n    use sonic_rs::Value;\n    let _: Option<Value> = None;\n}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![format!("{OUTSIDE}:2: sonic_rs::Value"), format!("{OUTSIDE}:3: Value")]
    );
}

#[test]
fn the_processor_tree_is_reported_outside_its_owners() {
    let source = "fn f(v: jsonld_syntax::Value) -> jstrict::Value { todo!() }\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![format!("{OUTSIDE}:1: jsonld_syntax::Value"), format!("{OUTSIDE}:1: jstrict::Value")]
    );
}

#[test]
fn the_processor_tree_re_exported_by_the_jsonld_facade_is_reported_too() {
    let source = "fn f(v: jsonld::syntax::Value) {}\n";
    assert_eq!(reports(OUTSIDE, source), vec![format!("{OUTSIDE}:1: jsonld::syntax::Value")]);
    assert_eq!(reports("crates/andromeda-jsonld/src/engine/expansion.rs", source), Vec::<String>::new());
}

#[test]
fn the_processor_tree_is_admitted_in_the_engine_and_the_literal_crate() {
    let source = "fn f(v: jsonld_syntax::Value) -> jstrict::Value { todo!() }\n";
    assert_eq!(reports("crates/andromeda-jsonld/src/engine/expansion.rs", source), Vec::<String>::new());
    assert_eq!(reports("crates/andromeda-json-literal/src/equality.rs", source), Vec::<String>::new());
}

#[test]
fn a_sonic_tree_is_reported_in_the_processor_owners_too() {
    let source = "fn f() -> sonic_rs::Value { todo!() }\n";
    assert_eq!(
        reports("crates/andromeda-jsonld/src/engine/expansion.rs", source),
        vec!["crates/andromeda-jsonld/src/engine/expansion.rs:1: sonic_rs::Value".to_owned()]
    );
}

#[test]
fn a_production_value_fails_the_gate_with_its_file_and_line() {
    let report = violation_report(&[site(OUTSIDE, 7)]).unwrap_or_default();
    assert!(report.ends_with(&format!("\n  {OUTSIDE}:7: sonic_rs::Value")), "{report}");
}

#[test]
fn every_site_is_reported_on_its_own_line() {
    let report = violation_report(&[site(OUTSIDE, 1), site(OUTSIDE, 2)]).unwrap_or_default();
    assert!(
        report.contains(&format!("\n  {OUTSIDE}:1: sonic_rs::Value\n  {OUTSIDE}:2: sonic_rs::Value")),
        "{report}"
    );
}

#[test]
fn a_workspace_without_sites_passes_the_gate() {
    assert_eq!(violation_report(&[]), None);
}

#[test]
fn a_parent_import_reached_through_crate_counts_in_the_child() {
    let parent = "crates/andromeda-http-entity/src/entity.rs";
    let child = "crates/andromeda-http-entity/src/entity/append_attributes.rs";
    let modules = [
        (parent, "use sonic_rs::Value;\nmod append_attributes;\n"),
        (child, "use crate::entity::{Value, Other};\nfn f() -> Vec<Value> { todo!() }\n"),
    ];
    assert_eq!(
        reports_beside(&modules, child),
        vec![format!("{child}:1: crate::entity::Value"), format!("{child}:2: Value")]
    );
}

#[test]
fn a_parent_import_reached_through_super_counts_in_a_grandchild() {
    let parent = "crates/andromeda-temporal/src/temporal/mod.rs";
    let child = "crates/andromeda-temporal/src/temporal/read.rs";
    let grandchild = "crates/andromeda-temporal/src/temporal/read/split.rs";
    let modules = [
        (parent, "use sonic_rs::Value as Json;\n"),
        (child, "use super::Json;\n"),
        (grandchild, "use super::super::Json;\nuse super::Json as Again;\n"),
    ];
    assert_eq!(
        reports_beside(&modules, grandchild),
        vec![format!("{grandchild}:1: super::super::Json"), format!("{grandchild}:2: super::Json")]
    );
}

#[test]
fn a_same_named_type_of_another_module_is_not_counted() {
    let parent = "crates/andromeda-entity/src/query.rs";
    let child = "crates/andromeda-entity/src/query/filter.rs";
    let modules = [(parent, "pub struct Value;\n"), (child, "use crate::query::Value;\nfn f(v: Value) {}\n")];
    assert_eq!(reports_beside(&modules, child), Vec::<String>::new());
}

#[test]
fn a_toml_table_or_value_in_production_code_is_reported() {
    let source = "struct Section {\n    extras: toml::Table,\n    one: toml::Value,\n}\nfn walk(map: &toml::map::Map<String, toml::Value>) {}\n";
    assert_eq!(
        reports(OUTSIDE, source),
        vec![
            format!("{OUTSIDE}:2: toml::Table"),
            format!("{OUTSIDE}:3: toml::Value"),
            format!("{OUTSIDE}:5: toml::map::Map"),
            format!("{OUTSIDE}:5: toml::Value"),
        ]
    );
}

#[test]
fn toml_text_conversions_are_not_a_tree() {
    let source = "fn render(section: &Section) -> Result<String, toml::ser::Error> { toml::to_string(section) }\n";
    assert_eq!(reports(OUTSIDE, source), Vec::<String>::new());
}

#[test]
fn the_toml_tree_is_admitted_only_in_the_source_extras_value() {
    let source = "struct SourceExtras(toml::Table);\n";
    assert_eq!(
        reports("crates/andromeda-configuration/src/schema/source_extras.rs", source),
        Vec::<String>::new()
    );
    assert_eq!(
        reports("crates/andromeda-configuration/src/schema/server.rs", source),
        vec!["crates/andromeda-configuration/src/schema/server.rs:1: toml::Table".to_owned()]
    );
}
