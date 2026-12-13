//! The contexts one `@context` value names, as written.
//!
//! JSON-LD 1.1 section 9.15 gives a `@context` value exactly four shapes: `null`,
//! a reference to a remote context, a context definition written in place, or
//! an array of those. Everything the broker decides about a context a request
//! named is decided entry by entry: which core references it drops (clause
//! 5.5.7), what it leaves in force last (clause 4.4), and which documents it
//! reaches. [`ContextEntry`] is that reading of an admitted `@context` text,
//! each entry still a slice of it.
//!
//! The value a document is processed under, and the one a response names, are
//! assembled from such entries ([`written_entries`]): every entry is already
//! JSON text, so the assembly writes text and builds no tree.
//!
//! A definition written in place loses here what the broker leaves out of it:
//! an `@import` of a core context, from the value a document is processed
//! under and from the one a response names ([`without_core`]), and a `@base`
//! the broker gives no effect, from the value a document is processed under
//! ([`without_core_or_base`]), from a context document checked before it is
//! used or stored, and from the context a forwarded request carries
//! ([`without_base`]). One rule of the engine decides which `@base` is left
//! out: `null` or an IRI reference, never a value that makes the context
//! invalid. The value a response names keeps every `@base` the client wrote.

use crate::{
    core_context_precedence::{defines_nothing, is_core_context_json_string},
    engine::document_base::is_removable_base,
};
use andromeda_json_literal::{
    JsonLiteral,
    admission::JsonLiteralError,
    json_text::quoted,
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_vocabulary::keyword;
use std::borrow::Cow;

/// One context a `@context` value names.
#[derive(Debug, Clone)]
pub enum ContextEntry<'a> {
    /// `null`, which clears the active context (JSON-LD 1.1 section 4.1).
    Null,
    /// A reference to a remote context document, as written.
    Reference(Cow<'a, str>),
    /// A context definition written in place.
    Definition(ContextDefinition<'a>),
    /// A value no `@context` entry takes, such as a boolean, a number or a
    /// nested array, kept as written for the processor to refuse.
    Malformed(JsonPiece<'a>),
}

/// A context definition written in place, possibly without members the broker
/// leaves out of it.
#[derive(Debug, Clone)]
pub struct ContextDefinition<'a> {
    /// The definition object as written.
    written: JsonPiece<'a>,
    /// The members it is written with once the broker left one out of it, in
    /// written order; `None` while it stands as the client wrote it.
    kept: Option<Vec<(Cow<'a, str>, JsonPiece<'a>)>>,
}

/// What the broker leaves out of a context definition written in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftOut {
    /// Its `@import` of a core context.
    CoreImport,
    /// Its `@import` of a core context and a `@base` the broker gives no
    /// effect.
    CoreImportAndBase,
    /// A `@base` the broker gives no effect.
    Base,
}

/// A definition once the broker left out of it what it leaves out.
enum ReducedDefinition<'a> {
    /// Nothing was left out.
    Unchanged(ContextDefinition<'a>),
    /// A member was left out, a core `@import` among them when `named_core`
    /// says so and a `@base` when `left_out_base` does.
    Reduced {
        /// The definition without the members left out.
        definition: ContextDefinition<'a>,
        /// Whether the member left out was an `@import` of a core context.
        named_core: NamedCore,
        /// Whether a `@base` was left out.
        left_out_base: LeftOutBase,
    },
}

/// The entries of a `@context` value, in the order JSON-LD processes them:
/// none for `null`, each element of an array, and the value itself otherwise.
#[must_use]
pub fn context_entries(context: JsonPiece<'_>) -> Vec<ContextEntry<'_>> {
    match context.kind() {
        JsonKind::Null => Vec::new(),
        JsonKind::Array => context.elements().unwrap_or_default().into_iter().map(ContextEntry::of).collect(),
        JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Object => vec![ContextEntry::of(context)],
    }
}

impl<'a> ContextEntry<'a> {
    /// One element of a `@context` value, read as the entry it is.
    #[must_use]
    pub fn of(entry: JsonPiece<'a>) -> ContextEntry<'a> {
        match entry.kind() {
            JsonKind::Null => ContextEntry::Null,
            JsonKind::String => entry.as_str().map_or(ContextEntry::Malformed(entry), ContextEntry::Reference),
            JsonKind::Object => ContextEntry::Definition(ContextDefinition { written: entry, kept: None }),
            JsonKind::Boolean | JsonKind::Number | JsonKind::Array => ContextEntry::Malformed(entry),
        }
    }

    /// A reference to `url`.
    #[must_use]
    pub const fn reference(url: &'a str) -> ContextEntry<'a> {
        ContextEntry::Reference(Cow::Borrowed(url))
    }

    /// Write the entry as JSON text onto `written`.
    pub(crate) fn write(&self, written: &mut String) {
        match self {
            ContextEntry::Null => written.push_str("null"),
            ContextEntry::Reference(reference) => written.push_str(&quoted(reference)),
            ContextEntry::Definition(definition) => definition.write(written),
            ContextEntry::Malformed(piece) => written.push_str(piece.text().trim()),
        }
    }
}

impl<'a> ContextDefinition<'a> {
    /// The definition object as written.
    #[must_use]
    pub const fn written(&self) -> JsonPiece<'a> {
        self.written
    }

    /// The context the definition imports (JSON-LD 1.1 section 4.1.10), unless
    /// the broker left that import out.
    #[must_use]
    pub fn import(&self) -> Option<Cow<'a, str>> {
        let import = match &self.kept {
            Some(members) => JsonPiece::member_among(members, keyword::IMPORT),
            None => self.written.member(keyword::IMPORT),
        };
        import.and_then(JsonPiece::as_str)
    }

    /// The definition without the members `left_out` names, its members read
    /// once for all of them.
    ///
    /// JSON-LD 1.1 section 4.1.10 merges an imported context into the
    /// definition that imports it, so an imported core context is an earlier,
    /// protected occurrence of it; clause 5.5.7 gives the core context
    /// absolute precedence however a user context names it, so the import goes
    /// like every other core reference. A `@base` goes because an NGSI-LD
    /// document has no base IRI, when [`is_removable_base`] says it may.
    fn reduced(self, left_out: LeftOut) -> ReducedDefinition<'a> {
        let Some(members) = self.written.members() else {
            return ReducedDefinition::Unchanged(self);
        };
        let leaves_out_core_import = match left_out {
            LeftOut::CoreImport | LeftOut::CoreImportAndBase => JsonPiece::member_among(&members, keyword::IMPORT)
                .and_then(JsonPiece::as_str)
                .is_some_and(|import| is_core_context_json_string(&import)),
            LeftOut::Base => false,
        };
        let leaves_out_base = match left_out {
            LeftOut::CoreImportAndBase | LeftOut::Base => JsonPiece::member_among(&members, keyword::BASE).is_some_and(is_removable_base),
            LeftOut::CoreImport => false,
        };
        if !leaves_out_core_import && !leaves_out_base {
            return ReducedDefinition::Unchanged(self);
        }
        let is_left_out = |key: &str| (leaves_out_core_import && key == keyword::IMPORT) || (leaves_out_base && key == keyword::BASE);
        let kept = members.into_iter().filter(|(key, _)| !is_left_out(key)).collect();
        ReducedDefinition::Reduced {
            definition: ContextDefinition {
                written: self.written,
                kept: Some(kept),
            },
            named_core: if leaves_out_core_import { NamedCore::Yes } else { NamedCore::No },
            left_out_base: if leaves_out_base { LeftOutBase::Yes } else { LeftOutBase::No },
        }
    }

    /// Whether the broker left members out of the definition and what is left
    /// defines nothing (only `@version` and `@protected`, or nothing at all).
    fn defines_nothing_once_reduced(&self) -> bool {
        self.kept
            .as_ref()
            .is_some_and(|members| defines_nothing(members.iter().map(|(key, _)| key.as_ref())))
    }

    /// Write the definition as JSON text onto `written`, without the members
    /// the broker left out of it.
    fn write(&self, written: &mut String) {
        match &self.kept {
            None => written.push_str(self.written.text().trim()),
            Some(members) => {
                written.push('{');
                for (index, (key, value)) in members.iter().enumerate() {
                    if index > 0 {
                        written.push(',');
                    }
                    written.push_str(&quoted(key));
                    written.push(':');
                    written.push_str(value.text().trim());
                }
                written.push('}');
            }
        }
    }
}

/// The contexts a request named once every core reference among them is taken
/// out, directly or through an `@import`.
#[derive(Debug, Clone)]
pub struct WithoutCore<'a> {
    /// The remaining contexts in order, repeats included.
    pub kept: Vec<ContextEntry<'a>>,
    /// Whether a core reference was taken out.
    pub named_core: NamedCore,
    /// Whether a `@base` a definition carried was taken out, which leaves the
    /// contexts another text than the one the client wrote, the core
    /// references aside.
    pub left_out_base: LeftOutBase,
}

/// Whether the broker took a `@base` out of a definition the request wrote in
/// place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOutBase {
    /// It took one out.
    Yes,
    /// It took none out.
    No,
}

/// Whether the contexts a request named included a core context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedCore {
    /// They named one, directly or through an `@import`.
    Yes,
    /// They named none.
    No,
}

/// Take every core reference out of `entries`.
///
/// Repeats are kept: JSON-LD processes an `@context` array in order, so
/// `[A, B, A]` leaves A's definitions in force where `[A, B]` leaves B's, and
/// clause 5.5.7 processes the context the call provided. A definition that held
/// nothing but the core import (and `@version` or `@protected`) is removed with
/// it.
#[must_use]
pub fn without_core(entries: Vec<ContextEntry<'_>>) -> WithoutCore<'_> {
    reduced_entries(entries, LeftOut::CoreImport)
}

/// Take every core reference out of `entries`, as [`without_core`] does, and
/// every `@base` a definition written in place carries that the broker gives no
/// effect: the contexts a document is processed under.
///
/// A definition that held nothing but such members (and `@version` or
/// `@protected`) is removed with them, so two requests whose contexts differ
/// only in their `@base` name the same contexts.
#[must_use]
pub fn without_core_or_base(entries: Vec<ContextEntry<'_>>) -> WithoutCore<'_> {
    reduced_entries(entries, LeftOut::CoreImportAndBase)
}

/// `entries` without the core references and the members of their
/// definitions `left_out` names.
fn reduced_entries(entries: Vec<ContextEntry<'_>>, left_out: LeftOut) -> WithoutCore<'_> {
    let mut named_core = NamedCore::No;
    let mut left_out_base = LeftOutBase::No;
    let mut kept = Vec::with_capacity(entries.len() + 1);
    for entry in entries {
        match entry {
            ContextEntry::Reference(reference) if is_core_context_json_string(&reference) => named_core = NamedCore::Yes,
            ContextEntry::Definition(definition) => match definition.reduced(left_out) {
                ReducedDefinition::Unchanged(definition) => kept.push(ContextEntry::Definition(definition)),
                ReducedDefinition::Reduced {
                    definition,
                    named_core: left_out_core,
                    left_out_base: left_out,
                } => {
                    if left_out_core == NamedCore::Yes {
                        named_core = NamedCore::Yes;
                    }
                    if left_out == LeftOutBase::Yes {
                        left_out_base = LeftOutBase::Yes;
                    }
                    if !definition.defines_nothing_once_reduced() {
                        kept.push(ContextEntry::Definition(definition));
                    }
                }
            },
            other @ (ContextEntry::Null | ContextEntry::Reference(_) | ContextEntry::Malformed(_)) => kept.push(other),
        }
    }
    WithoutCore {
        kept,
        named_core,
        left_out_base,
    }
}

/// `context`, a `@context` value, without the `@base` of every definition
/// written at its top level that the broker gives no effect; a clone of it when
/// it carries none.
///
/// Core references stay, and a definition that held nothing but a `@base`
/// stays as the empty definition, so every other entry keeps its place.
///
/// # Errors
///
/// Returns the [`JsonLiteralError`] of a value written again that is not
/// admissible JSON, which a value read from an admitted one never is.
pub fn without_base(context: &JsonLiteral) -> Result<JsonLiteral, JsonLiteralError> {
    written_without_base(context.piece()).map_or_else(|| Ok(context.clone()), |written| JsonLiteral::admit(&written))
}

/// `context` written again without the `@base` [`without_base`] leaves out,
/// in the shape it is written in; `None` when it carries none.
pub(crate) fn written_without_base(context: JsonPiece<'_>) -> Option<String> {
    let mut reduced_any = false;
    let entries: Vec<ContextEntry<'_>> = context_entries(context)
        .into_iter()
        .map(|entry| match entry {
            ContextEntry::Definition(definition) => match definition.reduced(LeftOut::Base) {
                ReducedDefinition::Unchanged(definition) => ContextEntry::Definition(definition),
                ReducedDefinition::Reduced { definition, .. } => {
                    reduced_any = true;
                    ContextEntry::Definition(definition)
                }
            },
            other @ (ContextEntry::Null | ContextEntry::Reference(_) | ContextEntry::Malformed(_)) => other,
        })
        .collect();
    let shape = match context.kind() {
        JsonKind::Array => EntriesShape::Array,
        JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Object => EntriesShape::Flattened,
    };
    reduced_any.then(|| written_entries(&entries, shape))
}

/// How several entries are written as one `@context` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntriesShape {
    /// Always as an array.
    Array,
    /// A single entry on its own, several as an array (clause 5.2.3: "flattened
    /// to a single string if necessary").
    Flattened,
}

/// `entries` written as one `@context` value.
#[must_use]
pub fn written_entries(entries: &[ContextEntry<'_>], shape: EntriesShape) -> String {
    let mut written = String::new();
    match (shape, entries) {
        (EntriesShape::Flattened, [single]) => single.write(&mut written),
        (EntriesShape::Array | EntriesShape::Flattened, several) => {
            written.push('[');
            for (index, entry) in several.iter().enumerate() {
                if index > 0 {
                    written.push(',');
                }
                entry.write(&mut written);
            }
            written.push(']');
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use crate::context_value::{
        ContextEntry,
        EntriesShape,
        NamedCore,
        context_entries,
        without_base,
        without_core,
        without_core_or_base,
        written_entries,
        written_without_base,
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
    use sonic_rs::json;

    /// The base the definitions below set.
    const BASE: &str = "http://example.org/things/";

    fn literal(value: &sonic_rs::Value) -> JsonLiteral {
        JsonLiteral::admit(&value.to_string()).expect("an admissible context")
    }

    /// The value a response names keeps every `@base` the client wrote; the
    /// value a document is processed under leaves it out, and a definition
    /// left with nothing of its own goes with it.
    #[test]
    fn a_base_stays_in_the_presented_entries_and_leaves_the_processed_ones() {
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        let context = JsonLiteral::admit(&format!(
            r#"[{{"@base":"{BASE}","t":"https://example.com/t"}},{{"@import":"{core}","@base":"{BASE}"}},{{"@base":null}}]"#
        ))
        .expect("an admissible context");

        let presented = without_core(context_entries(context.piece()));
        let processed = without_core_or_base(context_entries(context.piece()));

        pretty_assertions::assert_eq!(presented.named_core, NamedCore::Yes);
        pretty_assertions::assert_eq!(
            written_entries(&presented.kept, EntriesShape::Array),
            format!(r#"[{{"@base":"{BASE}","t":"https://example.com/t"}},{{"@base":"{BASE}"}},{{"@base":null}}]"#)
        );
        pretty_assertions::assert_eq!(processed.named_core, NamedCore::Yes);
        pretty_assertions::assert_eq!(written_entries(&processed.kept, EntriesShape::Array), r#"[{"t":"https://example.com/t"}]"#);
    }

    /// An `@import` of a context other than the core one still brings that
    /// context in, so a definition that loses its `@base` beside it stays.
    #[test]
    fn a_definition_importing_another_context_stays_once_its_base_is_left_out() {
        let context = literal(&json!({"@import": "https://example.com/imported.jsonld", "@base": BASE}));
        let processed = without_core_or_base(context_entries(context.piece()));

        pretty_assertions::assert_eq!(processed.named_core, NamedCore::No);
        pretty_assertions::assert_eq!(
            written_entries(&processed.kept, EntriesShape::Flattened),
            r#"{"@import":"https://example.com/imported.jsonld"}"#
        );
    }

    /// JSON-LD 1.1 section 9.15 admits only an IRI reference or `null` as a
    /// `@base`, so any other value stays for the processor to refuse.
    #[test]
    fn a_base_that_is_no_iri_reference_stays_where_it_is_written() {
        for base in [json!(true), json!(5), json!("a b")] {
            let context = literal(&json!({"@base": base, "t": "https://example.com/t"}));
            let processed = without_core_or_base(context_entries(context.piece()));
            pretty_assertions::assert_eq!(written_entries(&processed.kept, EntriesShape::Flattened), context.text(), "{base}");
            pretty_assertions::assert_eq!(written_without_base(context.piece()), None, "{base}");
        }
    }

    /// A context checked or forwarded keeps its shape, its core references and
    /// the place of every entry: only the `@base` goes.
    #[test]
    fn a_base_alone_is_left_out_of_a_context_written_again() {
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        for (written, expected) in [
            (
                json!([core, {"@base": BASE, "t": "https://example.com/t"}, "https://example.com/a.jsonld"]),
                json!([core, {"t": "https://example.com/t"}, "https://example.com/a.jsonld"]),
            ),
            (json!({"@base": "things/"}), json!({})),
            (json!([{"@base": null}]), json!([{}])),
            (json!({"@import": core, "@base": BASE}), json!({"@import": core})),
        ] {
            let context = literal(&written);
            let without: sonic_rs::Value = sonic_rs::from_str(without_base(&context).expect("admissible").text()).expect("JSON");
            pretty_assertions::assert_eq!(without, expected, "{written}");
        }
        let unbased = literal(&json!([core, {"t": "https://example.com/t"}]));
        pretty_assertions::assert_eq!(written_without_base(unbased.piece()), None);
        pretty_assertions::assert_eq!(without_base(&unbased).expect("admissible"), unbased);
    }

    #[test]
    fn an_array_names_its_elements_and_null_names_nothing() {
        let context = literal(&json!(["https://example.com/a.jsonld", {"t": "https://example.com/t"}, null, 3]));
        let entries = context_entries(context.piece());
        assert!(matches!(
            entries.as_slice(),
            [
                ContextEntry::Reference(_),
                ContextEntry::Definition(_),
                ContextEntry::Null,
                ContextEntry::Malformed(_)
            ]
        ));

        let null = JsonLiteral::null();
        assert!(context_entries(null.piece()).is_empty());
    }

    /// Clause 5.5.7: every core reference is taken out, a definition importing
    /// the core context loses the import and is removed when nothing else is
    /// left of it.
    #[test]
    fn core_references_and_core_imports_are_taken_out() {
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        let context = literal(&json!([
            core,
            "https://example.com/a.jsonld",
            {"@import": core, "@version": 1.1},
            {"@import": core, "t": "https://example.com/t"},
            "https://example.com/a.jsonld"
        ]));

        let retained = without_core(context_entries(context.piece()));

        pretty_assertions::assert_eq!(retained.named_core, NamedCore::Yes);
        pretty_assertions::assert_eq!(
            written_entries(&retained.kept, EntriesShape::Array),
            r#"["https://example.com/a.jsonld",{"t":"https://example.com/t"},"https://example.com/a.jsonld"]"#
        );
    }

    #[test]
    fn a_context_naming_no_core_keeps_everything() {
        let context = literal(&json!({"@import": "https://example.com/base.jsonld", "t": "https://example.com/t"}));
        let retained = without_core(context_entries(context.piece()));
        pretty_assertions::assert_eq!(retained.named_core, NamedCore::No);
        pretty_assertions::assert_eq!(
            written_entries(&retained.kept, EntriesShape::Flattened),
            r#"{"@import":"https://example.com/base.jsonld","t":"https://example.com/t"}"#
        );
    }

    #[test]
    fn a_flattened_single_reference_is_the_string_and_several_are_an_array() {
        let one = [ContextEntry::reference("https://example.com/a.jsonld")];
        pretty_assertions::assert_eq!(written_entries(&one, EntriesShape::Flattened), r#""https://example.com/a.jsonld""#);
        pretty_assertions::assert_eq!(written_entries(&one, EntriesShape::Array), r#"["https://example.com/a.jsonld"]"#);
        pretty_assertions::assert_eq!(written_entries(&[], EntriesShape::Flattened), "[]");
    }
}
