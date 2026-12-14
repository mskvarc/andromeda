use crate::json_value::{
    JSON_NESTING_LIMIT,
    text_admission::{
        ItemsTextRefusal,
        JsonTextRefusal,
        admit_json_items_within,
        admit_json_text,
        admit_observed_json_text,
        tests::{Told, limit},
    },
    text_observer::{ItemsObserver, JsonValueKind},
};

/// The members whose values each item's observer asks for as written.
const CAPTURED: &[&str] = &["c", "x"];

/// What a walk told of one item.
#[derive(Debug, PartialEq, Eq)]
struct ToldItem {
    /// What the item's observer was told.
    lines: Vec<String>,
    /// The item as written.
    written: String,
    /// The item's refusal, rendered.
    outcome: Result<(), String>,
}

/// What a walk over the items of a text told, in order.
#[derive(Debug, Default)]
struct Walked {
    /// The kind of the root.
    root: Option<JsonValueKind>,
    /// The items, in document order.
    items: Vec<ToldItem>,
}

impl<'de> ItemsObserver<'de> for Walked {
    type Item = Told<'static>;

    fn root(&mut self, kind: JsonValueKind) {
        self.root = Some(kind);
    }

    fn item(&mut self) -> Told<'static> {
        Told {
            capture: CAPTURED,
            ..Told::default()
        }
    }

    fn closed(&mut self, item: Told<'static>, written: &'de str, outcome: Result<(), JsonTextRefusal>) {
        self.items.push(ToldItem {
            lines: item.lines,
            written: written.to_owned(),
            outcome: outcome.map_err(|refused| refused.to_string()),
        });
    }
}

/// What the walk over the items of `text` told, under a limit of `values`
/// when one is given, or its refusal rendered.
fn walked(text: &str, values: Option<usize>) -> Result<Walked, String> {
    let mut walked = Walked::default();
    match admit_json_items_within(text.as_bytes(), values.map(limit), &mut walked) {
        Ok(()) => Ok(walked),
        Err(ItemsTextRefusal::OverLimit(exceeded)) => Err(format!("over {}", exceeded.limit)),
        Err(ItemsTextRefusal::Syntax(source)) => Err(format!("syntax: {}", JsonTextRefusal::Syntax(source))),
    }
}

/// What a walk over `item` alone tells an observer, and its refusal.
fn alone(item: &str) -> ToldItem {
    let mut told = Told {
        capture: CAPTURED,
        ..Told::default()
    };
    let outcome = admit_observed_json_text(item.as_bytes(), &mut told).map_err(|refused| refused.to_string());
    ToldItem {
        lines: told.lines,
        written: item.to_owned(),
        outcome,
    }
}

/// Each item of a root array is told, located and refused as a walk over the
/// item alone tells, locates and refuses it.
#[test]
fn each_item_is_refused_as_a_walk_over_the_item_alone_refuses_it() {
    // The reverse solidus of the unicode escape is a format argument, so no tool rewrites the escape into the character it names.
    let nul = format!(r#"{{"n":"{}u0000"}}"#, '\\');
    let items = [
        r#"{"a":1}"#,
        r#"{"b":1e-16384}"#,
        r#"{"c":{"d":1,"d":2}}"#,
        nul.as_str(),
        "[1,2]",
        r#""s""#,
        r#"{"x":[{"y":1e999999}]}"#,
        "{}",
    ];
    let walked = walked(&format!("[{}]", items.join(",")), None).expect("an admitted text");
    pretty_assertions::assert_eq!(walked.root, Some(JsonValueKind::Array));
    let expected: Vec<ToldItem> = items.iter().map(|item| alone(item)).collect();
    pretty_assertions::assert_eq!(walked.items, expected);
    pretty_assertions::assert_eq!(expected.iter().filter_map(|item| item.outcome.as_ref().err()).count(), 4, "{expected:?}");
}

/// A text past the limit is refused for its size whatever was refused inside
/// its items before the limit was passed, and before a later syntax error; a
/// syntax error before the limit is passed is a syntax error.
#[test]
fn the_limit_outranks_every_item_refusal_but_an_earlier_syntax_error() {
    let refused_items = r#"[{"a":1e-16384},{"a":1,"a":2},3,4]"#;
    pretty_assertions::assert_eq!(walked(refused_items, Some(4)).map(|walked| walked.items), Err("over 4".to_owned()));
    pretty_assertions::assert_eq!(walked("[1,2,3,4,", Some(3)).map(|walked| walked.items), Err("over 3".to_owned()));
    assert!(
        walked("[1,", Some(10)).is_err_and(|refused| refused.starts_with("syntax: ")),
        "a syntax error before the limit"
    );
    let within = walked(refused_items, Some(10)).expect("an admitted text");
    pretty_assertions::assert_eq!(
        within.items.iter().map(|item| item.outcome.is_err()).collect::<Vec<_>>(),
        [true, true, false, false]
    );
}

/// A root that is no array has no item, and what it holds is not refused.
#[test]
fn a_root_that_is_no_array_reports_no_item() {
    for (text, kind) in [
        (r#"{"a":1e-16384}"#, JsonValueKind::Object),
        ("5", JsonValueKind::Number),
        (r#""x""#, JsonValueKind::String),
    ] {
        let walked = walked(text, Some(10)).expect("an admitted text");
        pretty_assertions::assert_eq!(walked.root, Some(kind), "{text}");
        assert!(walked.items.is_empty(), "{text}: {:?}", walked.items);
    }
}

#[test]
fn an_empty_array_reports_no_item() {
    for text in ["[]", " [ ] "] {
        let walked = walked(text, None).expect("an admitted text");
        pretty_assertions::assert_eq!(walked.root, Some(JsonValueKind::Array), "{text}");
        assert!(walked.items.is_empty(), "{text}: {:?}", walked.items);
    }
}

/// The nesting limit counts from the root of the text, the array around the
/// items included: an item nesting one container fewer than the limit is
/// admitted, and one container more fails the text where it opens, as the
/// walk over the whole text fails it.
#[test]
fn an_item_nesting_past_the_reader_fails_the_text() {
    let nested = |depth: usize| format!("[{}{}]", "[".repeat(depth), "]".repeat(depth));
    let admitted = walked(&nested(JSON_NESTING_LIMIT - 1), None).expect("an admitted text");
    pretty_assertions::assert_eq!(
        admitted.items.iter().map(|item| item.written.clone()).collect::<Vec<_>>(),
        [format!("{}{}", "[".repeat(JSON_NESTING_LIMIT - 1), "]".repeat(JSON_NESTING_LIMIT - 1))]
    );
    let deep = nested(JSON_NESTING_LIMIT);
    let whole = admit_json_text(deep.as_bytes()).expect_err("nested past the limit");
    assert!(matches!(whole, JsonTextRefusal::Syntax(_)), "{whole}");
    pretty_assertions::assert_eq!(walked(&deep, None).map(|walked| walked.items), Err(format!("syntax: {whole}")));
    assert!(
        whole.to_string().ends_with(&format!("column {}", JSON_NESTING_LIMIT + 1)),
        "the refusal stands at the container past the limit: {whole}"
    );
}

#[test]
fn item_text_leaves_out_the_whitespace_around_it() {
    let walked = walked("[ {\"a\" : 1} ,\n 2 ]", None).expect("an admitted text");
    pretty_assertions::assert_eq!(walked.items.iter().map(|item| item.written.as_str()).collect::<Vec<_>>(), [r#"{"a" : 1}"#, "2"]);
}
