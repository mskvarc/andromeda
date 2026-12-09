//! Every request body type declares how it is read within the decode bounds,
//! and the declaration agrees with what the type holds.
//!
//! A geometry is recorded ordinate by ordinate and a growing member entry by
//! entry, so a body type holding either is read within the bounds the HTTP
//! stack publishes, or says that it reads its geometry whole. The compiler
//! makes every `impl RequestBody` declare its `BOUNDING`. This gate checks that
//! the declaration is true: it reads the variant each production impl names,
//! then walks the types of the body's fields, and of theirs, by name. A walk
//! that reaches one of [`BOUNDED_TYPES`] is a hit. `NothingToBound` with a hit
//! fails, and so does `GeometryReadWhole` without one. A declaration written
//! through anything but the variant itself fails, so the choice stays visible
//! where the body is declared, and a tree with no impl at all fails, so a
//! rename cannot leave the gate checking nothing.
//!
//! A type is found by its name among the broker's production sources, every
//! definition of a name counting. A name the workspace does not define (a
//! standard or third-party type) ends the walk there, though its generic
//! arguments are walked. A path through a generic parameter of the type that
//! holds it, such as `S::Attribute`, or through `Self`, names no type of its
//! own.

use crate::source_scan::{is_broker_production, is_test_only, item_is_test_only, workspace_sources};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry},
    path::Path,
};
use strum::{Display, EnumString};
use syn::{
    Expr,
    File,
    Generics,
    Ident,
    ImplItem,
    Item,
    ItemEnum,
    ItemImpl,
    ItemStruct,
    ItemType,
    Type,
    TypePath,
    visit::{Visit, visit_item, visit_item_enum, visit_item_impl, visit_item_struct, visit_item_type, visit_type_path},
};

/// The trait whose implementors are request body types.
const REQUEST_BODY: &str = "RequestBody";

/// The associated constant an implementor declares its bounding in.
const DECLARATION: &str = "BOUNDING";

/// The enum whose variants are the choices.
const BOUNDING: &str = "Bounding";

/// The types whose holder has something to bound: the geometries, and the
/// bodies the bounded node reading applies to.
const BOUNDED_TYPES: [&str; 6] = [
    "Geometry",
    "WrittenGeometry",
    "Entity",
    "EntityPatch",
    "WrittenTemporalEntity",
    "WrittenAttribute",
];

/// Assert that every production request body type declares a bounding the
/// gate can read, and that the declaration agrees with what the type holds.
///
/// # Panics
///
/// Panics on a declaration that disagrees with the type or cannot be read,
/// when no request body type is found, or when a source cannot be read or
/// parsed.
pub fn assert_request_bodies_declare_what_they_bound(workspace_root: &str) {
    let sources = workspace_sources(Path::new(workspace_root));
    let failures = bounding_failures(
        sources
            .iter()
            .filter(|source| is_broker_production(&source.workspace_path))
            .map(|source| (source.workspace_path.as_str(), &source.syntax)),
    );
    assert!(
        failures.is_empty(),
        "a request body type declares a bounding that disagrees with what it holds; read a type that holds a geometry or a growing member within the bounds, and declare the choice as a `Bounding` variant written at the impl:\n{}",
        failures.join("\n")
    );
}

/// How a request body type declares it is read within the decode bounds.
#[derive(Clone, Copy, Debug, Display, EnumString, Eq, PartialEq)]
enum Choice {
    /// The type holds nothing to bound.
    NothingToBound,
    /// The type reads the geometry it holds whole.
    GeometryReadWhole,
    /// The type is read within the bounds.
    Within,
}

/// One production `impl RequestBody` and the choice it declares.
#[derive(Debug)]
struct Declaration {
    /// Workspace-relative path of the source.
    path: String,
    /// One-based line of the declaration, or of the impl when it declares
    /// none.
    line: usize,
    /// The name of the body type.
    body: String,
    /// The choice, when the declaration names a variant itself.
    choice: Option<Choice>,
}

/// The names of the types each type the workspace defines holds in its fields,
/// every definition of one name merged.
type HeldTypes = BTreeMap<String, BTreeSet<String>>;

/// Every failure of the request body types `sources` declare, as
/// `path:line` and the disagreement.
fn bounding_failures<'source>(sources: impl IntoIterator<Item = (&'source str, &'source File)>) -> Vec<String> {
    let mut survey = Survey::default();
    for (path, syntax) in sources {
        SourceSurvey { path, survey: &mut survey }.visit_file(syntax);
    }
    if survey.declarations.is_empty() {
        return vec![format!(
            "no production `impl {REQUEST_BODY} for` a type was found, so no declaration was checked"
        )];
    }
    survey
        .declarations
        .iter()
        .filter_map(|declaration| declaration_failure(declaration, &survey.held))
        .collect()
}

/// The failure of one declaration, when it disagrees with what its type holds
/// or names no variant.
fn declaration_failure(declaration: &Declaration, held: &HeldTypes) -> Option<String> {
    let Declaration { path, line, body, choice } = declaration;
    match choice {
        None => Some(format!(
            "{path}:{line} {body} declares no `{DECLARATION}` the gate can read; write `{BOUNDING}::{}`, `{BOUNDING}::{}` or `{BOUNDING}::{}(reading)` itself",
            Choice::NothingToBound,
            Choice::GeometryReadWhole,
            Choice::Within
        )),
        Some(Choice::Within) => None,
        Some(Choice::NothingToBound) => reach(body, held).map(|chain| {
            format!(
                "{path}:{line} {body} declares `{BOUNDING}::{}` and holds {}; read it within the bounds",
                Choice::NothingToBound,
                chain.join(" > ")
            )
        }),
        Some(Choice::GeometryReadWhole) => match reach(body, held) {
            Some(_) => None,
            None => Some(format!(
                "{path}:{line} {body} declares `{BOUNDING}::{}` and holds no geometry; declare `{BOUNDING}::{}`",
                Choice::GeometryReadWhole,
                Choice::NothingToBound
            )),
        },
    }
}

/// The shortest chain of type names from `body` to a bounded type its fields
/// reach, when they reach one.
fn reach<'held>(body: &'held str, held: &'held HeldTypes) -> Option<Vec<&'held str>> {
    let mut parents = BTreeMap::from([(body, None)]);
    let mut queue = VecDeque::from([body]);
    while let Some(name) = queue.pop_front() {
        if BOUNDED_TYPES.contains(&name) {
            let mut chain = vec![name];
            let mut current = name;
            while let Some(&Some(parent)) = parents.get(current) {
                chain.push(parent);
                current = parent;
            }
            chain.reverse();
            return Some(chain);
        }
        for inner in held.get(name).into_iter().flatten() {
            if let Entry::Vacant(slot) = parents.entry(inner.as_str()) {
                slot.insert(Some(name));
                queue.push_back(inner);
            }
        }
    }
    None
}

/// The declarations and the held types of every source surveyed.
#[derive(Debug, Default)]
struct Survey {
    /// Every production `impl RequestBody`.
    declarations: Vec<Declaration>,
    /// What each type the workspace defines holds.
    held: HeldTypes,
}

/// Surveys one production source, outside test-only items.
struct SourceSurvey<'survey> {
    /// Workspace-relative path of the source.
    path: &'survey str,
    /// Where the survey is recorded.
    survey: &'survey mut Survey,
}

impl SourceSurvey<'_> {
    /// Record that the type `name`, generic over `generics`, holds `fields`.
    fn define<'ast>(&mut self, name: &Ident, generics: &Generics, fields: impl IntoIterator<Item = &'ast Type>) {
        let mut names = HeldNames {
            parameters: generics.type_params().map(|parameter| parameter.ident.to_string()).collect(),
            names: BTreeSet::new(),
        };
        for field in fields {
            names.visit_type(field);
        }
        self.survey.held.entry(name.to_string()).or_default().extend(names.names);
    }

    /// Record the declaration of `item`, an impl of [`REQUEST_BODY`].
    fn declare(&mut self, item: &ItemImpl) {
        let Type::Path(body) = item.self_ty.as_ref() else {
            return;
        };
        let Some(body) = body.path.segments.last() else {
            return;
        };
        let declared = item.items.iter().find_map(|member| {
            if let ImplItem::Const(constant) = member
                && constant.ident == DECLARATION
                && !is_test_only(&constant.attrs)
            {
                Some(constant)
            } else {
                None
            }
        });
        self.survey.declarations.push(Declaration {
            path: self.path.to_owned(),
            line: declared.map_or_else(|| item.impl_token.span.start().line, |constant| constant.ident.span().start().line),
            body: body.ident.to_string(),
            choice: declared.and_then(|constant| declared_choice(&constant.expr)),
        });
    }
}

impl<'ast> Visit<'ast> for SourceSurvey<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        self.define(&item.ident, &item.generics, item.fields.iter().map(|field| &field.ty));
        visit_item_struct(self, item);
    }

    fn visit_item_enum(&mut self, item: &'ast ItemEnum) {
        self.define(
            &item.ident,
            &item.generics,
            item.variants.iter().flat_map(|variant| variant.fields.iter().map(|field| &field.ty)),
        );
        visit_item_enum(self, item);
    }

    fn visit_item_type(&mut self, item: &'ast ItemType) {
        self.define(&item.ident, &item.generics, [item.ty.as_ref()]);
        visit_item_type(self, item);
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        let implements_request_body = item
            .trait_
            .as_ref()
            .and_then(|(implemented, _)| implemented.segments.last())
            .is_some_and(|implemented| implemented.ident == REQUEST_BODY);
        if implements_request_body {
            self.declare(item);
        }
        visit_item_impl(self, item);
    }
}

/// The choice `expression` names: a unit variant written as a path, or
/// `Within` called with its reading.
fn declared_choice(expression: &Expr) -> Option<Choice> {
    if let Expr::Path(written) = expression {
        return variant(&written.path).filter(|choice| *choice != Choice::Within);
    }
    if let Expr::Call(call) = expression
        && let Expr::Path(written) = call.func.as_ref()
        && call.args.len() == 1
    {
        return variant(&written.path).filter(|choice| *choice == Choice::Within);
    }
    None
}

/// The variant a path ending `Bounding::<variant>` names.
fn variant(path: &syn::Path) -> Option<Choice> {
    let segments = path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
    match segments.as_slice() {
        [.., owner, name] if owner == BOUNDING => name.parse().ok(),
        [..] => None,
    }
}

/// Collects the names of the types a field's type names, read under the
/// generic parameters of the type that holds it.
struct HeldNames {
    /// The type parameters of the holding type.
    parameters: BTreeSet<String>,
    /// The names found.
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for HeldNames {
    fn visit_type_path(&mut self, written: &'ast TypePath) {
        let projected = written.qself.is_some()
            || written
                .path
                .segments
                .first()
                .is_some_and(|first| first.ident == "Self" || self.parameters.iter().any(|parameter| first.ident == parameter));
        if !projected && let Some(last) = written.path.segments.last() {
            self.names.insert(last.ident.to_string());
        }
        visit_type_path(self, written);
    }
}

#[cfg(test)]
mod tests {
    use crate::request_body_bounding::bounding_failures;
    use pretty_assertions::assert_eq;

    const BODY_SOURCE: &str = "crates/andromeda-ngsi-ld-model/src/body.rs";

    fn failures(source: &str) -> Vec<String> {
        let syntax = syn::parse_file(source).unwrap();
        bounding_failures([(BODY_SOURCE, &syntax)])
    }

    fn declared(choice: &str, holding: &str) -> String {
        format!("{holding}\nstruct Body {{ held: Held }}\nimpl RequestBody for Body {{\n    const BOUNDING: Bounding<Body> = {choice};\n}}\n")
    }

    #[test]
    fn nothing_to_bound_on_a_type_reaching_a_geometry_through_a_nested_struct_and_a_vec_fails_naming_the_chain() {
        let source = declared(
            "Bounding::NothingToBound",
            "struct Area { outline: Vec<Geometry> }\nstruct Held { areas: Option<Area> }",
        );
        assert_eq!(
            failures(&source),
            [format!(
                "{BODY_SOURCE}:5 Body declares `Bounding::NothingToBound` and holds Body > Held > Area > Geometry; read it within the bounds"
            )]
        );
    }

    #[test]
    fn nothing_to_bound_on_a_type_reaching_an_entity_or_a_written_geometry_fails() {
        for (holding, bounded) in [
            ("struct Held { entities: Vec<Entity> }", "Entity"),
            ("enum Held { Shape(WrittenGeometry), Empty }", "WrittenGeometry"),
            ("type Held = Box<WrittenAttribute>;", "WrittenAttribute"),
        ] {
            let found = failures(&declared("Bounding::NothingToBound", holding));
            assert_eq!(found.len(), 1, "{holding}");
            assert!(
                found[0].ends_with(&format!("holds Body > Held > {bounded}; read it within the bounds")),
                "{found:?}"
            );
        }
    }

    #[test]
    fn geometry_read_whole_on_a_type_reaching_nothing_fails() {
        let source = declared("Bounding::GeometryReadWhole", "struct Held { name: String, tags: Vec<Tag> }\nstruct Tag(u8);");
        assert_eq!(
            failures(&source),
            [format!(
                "{BODY_SOURCE}:5 Body declares `Bounding::GeometryReadWhole` and holds no geometry; declare `Bounding::NothingToBound`"
            )]
        );
    }

    #[test]
    fn each_choice_that_agrees_with_what_its_type_holds_passes() {
        for (choice, holding) in [
            ("Bounding::Within(read_bounded_request_node)", "struct Held { location: Option<Geometry> }"),
            ("Bounding::Within(Body::held_within)", "struct Held { name: String }"),
            (
                "Bounding::GeometryReadWhole",
                "struct Held { geo_q: Clearable<Constraint> }\nstruct Constraint { reference: Geometry }",
            ),
            ("Bounding::NothingToBound", "struct Held { name: String, receivers: Vec<KeyValuePair> }"),
            ("request_body::Bounding::NothingToBound", "struct Held;"),
        ] {
            assert_eq!(failures(&declared(choice, holding)), [] as [String; 0], "{choice} {holding}");
        }
    }

    #[test]
    fn a_path_through_a_generic_parameter_or_self_names_no_type() {
        let holding = "struct Constraint<S: Stage> { property: Option<S::Attribute>, stage: PhantomData<S> }\nstruct Held { geo_q: Constraint<Written>, own: Option<<Held as Owner>::Geometry> }\nstruct Attribute { value: Geometry }";
        assert_eq!(failures(&declared("Bounding::NothingToBound", holding)), [] as [String; 0]);
    }

    #[test]
    fn a_bounding_written_through_another_constant_or_a_misplaced_variant_fails() {
        for choice in [
            "CHOICE",
            "Bounding::Within",
            "Bounding::NothingToBound(read)",
            "NothingToBound",
            "Shape::NothingToBound",
        ] {
            assert_eq!(
                failures(&declared(choice, "struct Held;")),
                [format!(
                    "{BODY_SOURCE}:4 Body declares no `BOUNDING` the gate can read; write `Bounding::NothingToBound`, `Bounding::GeometryReadWhole` or `Bounding::Within(reading)` itself"
                )],
                "{choice}"
            );
        }
    }

    #[test]
    fn an_impl_declaring_no_bounding_fails_on_its_impl_line() {
        assert_eq!(
            failures("struct Body;\nimpl RequestBody for Body {}\n"),
            [format!(
                "{BODY_SOURCE}:2 Body declares no `BOUNDING` the gate can read; write `Bounding::NothingToBound`, `Bounding::GeometryReadWhole` or `Bounding::Within(reading)` itself"
            )]
        );
    }

    #[test]
    fn a_tree_with_no_production_impl_fails() {
        for source in [
            "struct Body { location: Geometry }",
            "#[cfg(test)]\nmod tests {\n    impl RequestBody for Body {\n        const BOUNDING: Bounding<Body> = Bounding::NothingToBound;\n    }\n}\n",
        ] {
            assert_eq!(
                failures(source),
                ["no production `impl RequestBody for` a type was found, so no declaration was checked"],
                "{source}"
            );
        }
    }

    #[test]
    fn a_test_only_type_holds_nothing() {
        let source = format!(
            "{}#[cfg(test)]\nstruct Held {{ location: Geometry }}\n",
            declared("Bounding::NothingToBound", "")
        );
        assert_eq!(failures(&source), [] as [String; 0]);
    }
}
