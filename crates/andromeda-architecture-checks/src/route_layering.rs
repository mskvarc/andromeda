//! Every route is registered under its absolute path, and every middleware is a
//! typed tower layer.
//!
//! A router nested in another wraps each of its routes in one more boxed route,
//! which strips the mount prefix and rewrites the URI of every request it
//! routes. A layer built from `axum::middleware` boxes its future and clones
//! the service beneath it on every call. Both are paid on every request, so no
//! production source nests a router, through `nest` or `nest_service`, or names
//! `axum::middleware`, in its syntax or in the tokens of a macro call or
//! definition. A route family writes its paths with the API root macros of
//! `andromeda-http-extraction` and applies its layers as one tower stack.

use crate::{
    source_imports::{Imports, TestCode},
    source_scan::{collect_use_paths, is_production_path, workspace_sources},
    test_only::{impl_item_is_test_only, item_is_test_only},
};
use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use std::path::Path;
use syn::{
    ExprMethodCall,
    File,
    ImplItem,
    Item,
    ItemUse,
    Macro,
    spanned::Spanned,
    visit::{Visit, visit_expr_method_call, visit_impl_item, visit_item, visit_macro, visit_path},
};

/// The path prefixes that nest a router or build a middleware from
/// `axum::middleware`.
const FORBIDDEN_PATHS: &[&[&str]] = &[
    &["axum", "middleware"],
    &["axum", "Router", "nest"],
    &["axum", "Router", "nest_service"],
    &["axum", "routing", "Router", "nest"],
    &["axum", "routing", "Router", "nest_service"],
];

/// Assert that no production source nests a router or names
/// `axum::middleware`.
///
/// # Panics
///
/// Panics when a source does, or when a source cannot be read or parsed.
pub fn assert_no_nested_routers_or_axum_middleware(workspace_root: &str) {
    let violations = workspace_sources(Path::new(workspace_root))
        .iter()
        .filter(|source| is_production_path(&source.workspace_path))
        .flat_map(|source| source_violations(&source.workspace_path, &source.syntax))
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "a router is nested or a middleware is built from axum::middleware; register every route under its absolute path with the API root macros and apply middleware as typed tower layers:\n{}",
        violations.join("\n")
    );
}

/// The violations in the production source at `workspace_path`, each as
/// `path:line: what`.
fn source_violations(workspace_path: &str, syntax: &File) -> Vec<String> {
    let imports = Imports::of(syntax, TestCode::Skipped);
    let mut finder = LayeringFinder {
        path: workspace_path,
        imports: &imports,
        violations: Vec::new(),
    };
    finder.visit_file(syntax);
    finder.violations
}

/// Whether a full path starts with one of [`FORBIDDEN_PATHS`].
fn is_forbidden(segments: &[String]) -> bool {
    FORBIDDEN_PATHS
        .iter()
        .any(|forbidden| segments.len() >= forbidden.len() && forbidden.iter().zip(segments).all(|(expected, segment)| segment == expected))
}

/// Whether a call of the method `method` with `arguments` arguments nests a
/// router: `nest_service`, or `nest` with a path and a router. A `nest` taking
/// fewer arguments is another type's method, such as a JSON-LD term
/// definition's or a canonical writer's. Two or more counts, because a token
/// stream does not group the commas of a generic argument list.
fn nests_a_router(method: &str, arguments: usize) -> bool {
    match method {
        "nest" => arguments >= 2,
        "nest_service" => true,
        _other => false,
    }
}

/// Whether `token` is the punctuation character `character`.
fn is_punct(token: Option<&TokenTree>, character: char) -> bool {
    matches!(token, Some(TokenTree::Punct(punct)) if punct.as_char() == character)
}

/// The number of comma-separated arguments `token` holds when it is a
/// parenthesized group.
fn parenthesized_arguments(token: &TokenTree) -> Option<usize> {
    let TokenTree::Group(group) = token else {
        return None;
    };
    if group.delimiter() != Delimiter::Parenthesis {
        return None;
    }
    let tokens = group.stream().into_iter().collect::<Vec<_>>();
    let commas = tokens.iter().filter(|token| is_punct(Some(token), ',')).count();
    let trailing_comma = usize::from(is_punct(tokens.last(), ','));
    Some(if tokens.is_empty() { 0 } else { commas + 1 - trailing_comma })
}

/// The `::`-joined identifiers of the path that starts at `start` in `tokens`.
fn path_from(tokens: &[TokenTree], start: usize) -> Vec<String> {
    let mut segments = Vec::new();
    let mut index = start;
    while let Some(TokenTree::Ident(ident)) = tokens.get(index) {
        segments.push(ident.to_string());
        if !(is_punct(tokens.get(index + 1), ':') && is_punct(tokens.get(index + 2), ':')) {
            break;
        }
        index += 3;
    }
    segments
}

/// Finds the nested routers and `axum::middleware` names in one production
/// source, outside test-only items.
struct LayeringFinder<'source> {
    /// Workspace-relative path of the source.
    path: &'source str,
    /// What the source's imports bind.
    imports: &'source Imports,
    /// The violations found.
    violations: Vec<String>,
}

impl LayeringFinder<'_> {
    /// Record a forbidden path read through the source's imports, on `line`.
    fn path_on(&mut self, segments: &[String], line: usize) {
        if let Some(reading) = self.imports.readings(segments).into_iter().find(|reading| is_forbidden(reading)) {
            self.violations.push(format!("{}:{line}: names {}", self.path, reading.join("::")));
        }
    }

    /// Record every nested router and forbidden path in the tokens of a macro
    /// call or definition, which syn leaves unparsed.
    fn macro_tokens(&mut self, tokens: TokenStream) {
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        for (index, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => self.macro_tokens(group.stream()),
                TokenTree::Ident(ident) => self.macro_ident(&tokens, index, ident),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }

    /// Record the identifier at `index` of `tokens` when it is a method that
    /// nests a router, or the start of a forbidden path. An identifier after
    /// `::` was read with the path it continues.
    fn macro_ident(&mut self, tokens: &[TokenTree], index: usize, ident: &Ident) {
        let line = ident.span().start().line;
        let before = index.checked_sub(1).and_then(|before| tokens.get(before));
        if is_punct(before, '.') {
            let method = ident.to_string();
            let arguments = tokens.get(index + 1).and_then(parenthesized_arguments).unwrap_or(0);
            if nests_a_router(&method, arguments) {
                self.violations.push(format!("{}:{line}: nests a router with .{method}", self.path));
            }
        } else if !is_punct(before, ':') {
            self.path_on(&path_from(tokens, index), line);
        }
    }
}

impl<'ast> Visit<'ast> for LayeringFinder<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if impl_item_is_test_only(item) {
            return;
        }
        visit_impl_item(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        let line = item.use_token.span.start().line;
        collect_use_paths(&item.tree, &mut Vec::new(), &mut |segments| {
            if is_forbidden(segments) {
                self.violations.push(format!("{}:{line}: imports {}", self.path, segments.join("::")));
            }
        });
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments = path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
        self.path_on(&segments, path.span().start().line);
        visit_path(self, path);
    }

    fn visit_macro(&mut self, invocation: &'ast Macro) {
        // clone: reading a token stream consumes it, and the syntax tree keeps its own
        self.macro_tokens(invocation.tokens.clone());
        visit_macro(self, invocation);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if nests_a_router(&call.method.to_string(), call.args.len()) {
            self.violations.push(format!(
                "{}:{}: nests a router with .{}",
                self.path,
                call.method.span().start().line,
                call.method
            ));
        }
        visit_expr_method_call(self, call);
    }
}

#[cfg(test)]
mod tests {
    use crate::route_layering::source_violations;
    use pretty_assertions::assert_eq;

    const SOURCE_PATH: &str = "crates/andromeda-http-api/src/api.rs";

    fn violations(source: &str) -> Vec<String> {
        source_violations(SOURCE_PATH, &syn::parse_file(source).unwrap())
    }

    #[test]
    fn a_nested_router_in_production_code_fails_the_gate() {
        let source = "use axum::Router;\nfn assemble(api: Router) -> Router {\n    Router::new()\n        .nest(\"/x\", api)\n}\n";
        assert_eq!(violations(source), [format!("{SOURCE_PATH}:4: nests a router with .nest")]);
    }

    #[test]
    fn every_spelling_of_a_nested_router_fails_the_gate() {
        for source in [
            "fn assemble(api: Router) -> Router { Router::new().nest(API_ROOT, api) }",
            "fn assemble(api: Router) -> Router { Router::new().nest(ngsi_ld_path!(\"/x\"), api) }",
            "fn assemble(service: Files) -> Router { Router::new().nest_service(\"/x\", service) }",
            "fn assemble(api: Router) -> Router { axum::Router::nest(Router::new(), \"/x\", api) }",
            "use axum::routing::Router; fn assemble(api: Router) -> Router { Router::nest(Router::new(), \"/x\", api) }",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn axum_middleware_in_production_code_fails_the_gate() {
        for source in [
            "use axum::middleware::from_fn; fn layer() { from_fn(check); }",
            "fn layer() { axum::middleware::from_fn(check); }",
            "use axum::middleware; fn layer() { middleware::from_fn_with_state(state, check); }",
            "use axum::{Router, middleware::Next}; async fn check(request: Request, next: Next) {}",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
        assert_eq!(
            violations("fn layer() {\n    axum::middleware::from_fn(check);\n}"),
            [format!("{SOURCE_PATH}:2: names axum::middleware::from_fn")]
        );
    }

    #[test]
    fn a_nested_router_or_axum_middleware_inside_a_macro_fails_the_gate() {
        for source in [
            "macro_rules! mount { ($root:literal, $family:expr) => { Router::new().nest($root, $family) }; }",
            "fn assemble(files: Files) -> Router { family!(Router::new().nest_service(\"/x\", files)) }",
            "fn assemble(api: Router) -> Router { family!(Router::new().nest(\"/x\", api::<A, B>())) }",
            "use axum::Router; fn assemble(api: Router) -> Router { family!(Router::nest(Router::new(), \"/x\", api)) }",
            "fn layer() { layered!(axum::middleware::from_fn(check)); }",
            "use axum::middleware; fn layer() { layered!(middleware::from_fn(check)); }",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
        assert_eq!(
            violations("fn assemble(api: Router) -> Router {\n    family!(\n        Router::new().nest(\"/x\", api)\n    )\n}"),
            [format!("{SOURCE_PATH}:3: nests a router with .nest")]
        );
    }

    #[test]
    fn another_types_nest_method_inside_a_macro_passes_the_gate() {
        let source = "fn write(definition: &TermDefinition, writer: &mut Writer) { assert!(writer.nest(members).is_ok()); tracing::debug!(nested = ?definition.nest()); }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn a_nested_router_in_test_code_passes_the_gate() {
        let source = "#[cfg(test)] mod tests { use axum::middleware::from_fn; fn routes(api: Router) -> Router { Router::new().nest(\"/x\", api).layer(from_fn(check)) } }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn another_types_nest_method_passes_the_gate() {
        let source = "fn write(definition: &TermDefinition, writer: &mut Writer) { definition.nest(); writer.nest(members); writer.nest()?; }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn routes_under_absolute_paths_with_tower_layers_pass_the_gate() {
        let source = "use axum::{Router, routing::get}; use tower::ServiceBuilder; fn routes() -> Router { Router::new().route(ngsi_ld_path!(\"/types\"), get(query)).merge(other()).layer(ServiceBuilder::new().layer(echo)) }";
        assert_eq!(violations(source), [] as [String; 0]);
    }
}
