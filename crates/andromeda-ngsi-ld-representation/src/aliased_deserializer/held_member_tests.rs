use crate::{
    aliased_deserializer::AliasedDeserializer,
    compact_node::context_reading::ContextReading,
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
    held_member::{HeldMember, HeldReading, MemberHolding},
    redefining_term::RedefiningTerm,
};
use andromeda_json_literal::JsonLiteral;
use serde::Deserialize;

/// The keyword spellings, `v` a faithful term for `value`, `exp` a term
/// redefining `expiresAt` and `exps` one redefining it with `@set`.
fn aliases() -> CoreTermAliases {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("v", "value");
    aliases.redefine("exp", "expiresAt");
    aliases.redefine_within("exps", "expiresAt", TermContainer::Set);
    aliases
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Expiring {
    value: u8,
    #[serde(default)]
    expires_at: Option<String>,
}

fn literal(text: &str) -> JsonLiteral {
    JsonLiteral::admit(text).expect("JSON")
}

/// Which decoding of a body reads it.
#[derive(Debug, Clone, Copy)]
enum Decoding {
    /// The decoding of the body.
    First,
    /// A decoding retracing one that failed.
    Retracing,
}

/// `text` read as an [`Expiring`] through [`aliases`] by `decoding`, reading
/// through `holding` when one is given.
fn read_by(decoding: Decoding, text: &str, holding: Option<&MemberHolding>) -> Result<Expiring, serde_json::Error> {
    let aliases = aliases();
    let containers = ContainerTerms::none();
    let plain = ContextReading::new(&aliases, &containers);
    let reading = holding.map_or(plain, |holding| plain.holding(holding));
    let reading = match decoding {
        Decoding::First => reading,
        Decoding::Retracing => reading.retracing(),
    };
    let mut reader = serde_json::Deserializer::from_str(text);
    Expiring::deserialize(AliasedDeserializer::new(&mut reader, reading))
}

/// `text` read as an [`Expiring`] through [`aliases`], reading through
/// `holding` when one is given.
fn read(text: &str, holding: Option<&MemberHolding>) -> Result<Expiring, serde_json::Error> {
    read_by(Decoding::First, text, holding)
}

#[test]
fn a_member_under_a_redefining_term_with_no_reading_is_left_out_and_the_first_noted() {
    let holding = MemberHolding::default();
    let read = read(r#"{"exp": "2030-01-01T00:00:00Z", "v": 1, "exps": ["x"]}"#, Some(&holding)).expect("the body reads");
    pretty_assertions::assert_eq!(read, Expiring { value: 1, expires_at: None });
    pretty_assertions::assert_eq!(
        holding.into_unread(),
        Some(HeldMember::new(RedefiningTerm::new("exp", "expiresAt"), literal(r#""2030-01-01T00:00:00Z""#)))
    );
}

/// A retracing decoding meets the members in another order than the decoding
/// it retraces, so it notes none: the refusal stays that of the decoding.
#[test]
fn a_retracing_reading_leaves_a_member_with_no_reading_out_without_noting_it() {
    let holding = MemberHolding::default();
    let read = read_by(Decoding::Retracing, r#"{"exp": "x", "v": 1}"#, Some(&holding)).expect("the body reads");
    pretty_assertions::assert_eq!(read, Expiring { value: 1, expires_at: None });
    pretty_assertions::assert_eq!(holding.into_unread(), None);
}

#[test]
fn a_member_with_a_reading_is_read_in_the_core_members_place_as_its_reading_says() {
    let held = HeldMember::new(RedefiningTerm::new("exp", "expiresAt"), literal(r#""x""#));
    let as_read = MemberHolding::from_iter([(held.clone(), HeldReading::Read(literal(r#""y""#)))]);
    let as_written = MemberHolding::from_iter([(held, HeldReading::AsWritten)]);
    pretty_assertions::assert_eq!(
        read(r#"{"v": 1, "exp": "x"}"#, Some(&as_read)).expect("the body reads").expires_at.as_deref(),
        Some("y")
    );
    pretty_assertions::assert_eq!(
        read(r#"{"v": 1, "exp": "x"}"#, Some(&as_written))
            .expect("the body reads")
            .expires_at
            .as_deref(),
        Some("x")
    );
    pretty_assertions::assert_eq!(as_read.into_unread(), None);
}

/// A term with `@set` has an array of one read as its element, as a term
/// defining the core term faithfully has.
#[test]
fn a_set_of_one_read_as_written_under_a_set_term_is_its_element() {
    let held = HeldMember::new(RedefiningTerm::new("exps", "expiresAt").within(TermContainer::Set), literal(r#"["x"]"#));
    let holding = MemberHolding::from_iter([(held, HeldReading::AsWritten)]);
    pretty_assertions::assert_eq!(
        read(r#"{"v": 1, "exps": ["x"]}"#, Some(&holding))
            .expect("the body reads")
            .expires_at
            .as_deref(),
        Some("x")
    );
}

/// A reading that holds nothing reads the member under its core term, as a
/// body read under a context without a term redefining a core term reads it.
#[test]
fn a_reading_that_holds_nothing_reads_the_member_under_its_core_term() {
    pretty_assertions::assert_eq!(read(r#"{"v": 1, "exp": "x"}"#, None).expect("the body reads").expires_at.as_deref(), Some("x"));
}
