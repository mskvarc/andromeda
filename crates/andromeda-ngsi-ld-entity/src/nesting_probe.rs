//! Stored entity documents nesting one attribute as deeply as a test asks, in
//! each shape an attribute nests in (clause 4.5), as the expanded document
//! holds them.
//!
//! The documents are written as JSON text: a deep chain held as a JSON tree
//! costs stack at every level when it is written or dropped.

/// The expanded name of the attribute every probe nests.
pub(crate) const NESTED_ATTRIBUTE: &str = "https://example.org/nested";

/// The expanded name each nested node, and each nested sub-attribute, is a
/// member under.
const NESTED_MEMBER: &str = "https://example.org/inner";

/// The chains an attribute nests in, one link per level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NestingChain {
    /// A Property whose value is a chain of nodes.
    Nodes,
    /// A `ListProperty` whose `valueList` is a chain of lists.
    Lists,
    /// A `JsonProperty` whose JSON literal is a chain of objects.
    JsonObjects,
    /// A chain of sub-attributes, each a Property of a scalar.
    SubAttributes,
}

impl NestingChain {
    /// Every chain.
    pub(crate) const ALL: [NestingChain; 4] = [NestingChain::Nodes, NestingChain::Lists, NestingChain::JsonObjects, NestingChain::SubAttributes];
}

/// The expanded IRI of an NGSI-LD core term.
fn core(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/{term}")
}

/// `inner` wrapped `levels` times between `open` and `close`.
fn wrapped(levels: usize, open: &str, inner: &str, close: &str) -> String {
    format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
}

/// The text of an instance of `family` carrying `members`, each a member
/// name and its value's text, with the system times every stored instance
/// carries.
fn stored_instance(family: &str, members: &[(&str, &str)]) -> String {
    let created = format!(r#"[{{"@type":"{}","@value":"2026-01-01T00:00:00Z"}}]"#, core("DateTime"));
    let members = members.iter().map(|(name, value)| format!(r#","{name}":{value}"#)).collect::<Vec<_>>().concat();
    format!(
        r#"{{"@type":["{}"]{members},"{}":{created},"{}":{created}}}"#,
        core(family),
        core("modifiedAt"),
        core("createdAt")
    )
}

/// A chain of `levels` expanded nodes ending in a string value object.
pub(crate) fn node_chain(levels: usize) -> String {
    wrapped(levels, &format!(r#"{{"{NESTED_MEMBER}":["#), r#"{"@value":"leaf"}"#, "]}")
}

/// The stored attribute instance nesting `levels` levels in `chain`.
pub(crate) fn nested_instance(chain: NestingChain, levels: usize) -> String {
    match chain {
        NestingChain::Nodes => stored_instance("Property", &[(&core("hasValue"), &format!("[{}]", node_chain(levels)))]),
        NestingChain::Lists => {
            let lists = wrapped(levels.saturating_sub(1), r#"{"@list":["#, r#"{"@list":[{"@value":1}]}"#, "]}");
            stored_instance("ListProperty", &[(&core("hasValueList"), &format!("[{lists}]"))])
        }
        NestingChain::JsonObjects => {
            let objects = wrapped(levels, r#"{"k":"#, r#""leaf""#, "}");
            stored_instance("JsonProperty", &[(&core("hasJSON"), &format!(r#"[{{"@type":"@json","@value":{objects}}}]"#))])
        }
        NestingChain::SubAttributes => (0..levels).fold(stored_instance("Property", &[(&core("hasValue"), r#"[{"@value":1}]"#)]), |inner, _| {
            stored_instance("Property", &[(&core("hasValue"), r#"[{"@value":1}]"#), (NESTED_MEMBER, &format!("[{inner}]"))])
        }),
    }
}

/// The stored entity document of `id` holding `instance` under
/// [`NESTED_ATTRIBUTE`], beside the `extra` members, each a member name and
/// its value's text.
pub(crate) fn stored_entity(id: &str, instance: &str, extra: &[(&str, &str)]) -> String {
    let extra = extra.iter().map(|(name, value)| format!(r#","{name}":{value}"#)).collect::<Vec<_>>().concat();
    format!(r#"[{{"@id":"{id}","@type":["https://example.org/NestingProbe"],"{NESTED_ATTRIBUTE}":[{instance}]{extra}}}]"#)
}
