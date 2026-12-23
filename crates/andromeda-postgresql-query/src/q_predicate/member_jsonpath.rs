//! The jsonpaths of a member path (`attr[a.b]`) into a stored compound value.
//!
//! An expanded structured value keys its members by expanded name, each an
//! array of value nodes, and a JSON literal by the names its client wrote. A
//! `strict` path steps through a value held alone, as clause 4.9 evaluates a
//! trailing path; the others step over every value on the way.

use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_postgresql_seaquery::jsonb::escape_jsonpath_key;

/// The `strict` jsonpath reaching the values of the member an expanded
/// structured value holds under the expanded member names, through a member
/// holding exactly one value at every step before the last:
/// `strict $."<m1>" ? (@.size() == 1)[0]."<m2>"`.
pub(crate) fn expanded_member_jsonpath(members: &[AttributeName]) -> String {
    let mut jsonpath = String::from("strict $");
    for (position, member) in members.iter().enumerate() {
        if position > 0 {
            jsonpath.push_str(" ? (@.size() == 1)[0]");
        }
        jsonpath.push_str(".\"");
        jsonpath.push_str(&escape_jsonpath_key(member.as_str()));
        jsonpath.push('"');
    }
    jsonpath
}

/// The `strict` jsonpath reaching the member of a JSON literal under the names
/// as the client wrote them, through objects only: `strict $."<m1>"."<m2>"`.
pub(crate) fn literal_member_jsonpath(members: &[AttributeName]) -> String {
    format!("strict {}", literal_jsonpath(members))
}

/// The jsonpath reaching each value node an expanded structured value holds
/// under the expanded member names: `$."<m1>"[*]."<m2>"[*]`.
#[must_use]
pub fn expanded_jsonpath(members: &[AttributeName]) -> String {
    let mut jsonpath = String::from("$");
    for member in members {
        jsonpath.push_str(".\"");
        jsonpath.push_str(&escape_jsonpath_key(member.as_str()));
        jsonpath.push_str("\"[*]");
    }
    jsonpath
}

/// The jsonpath reaching a member of a JSON literal under the names as the
/// client wrote them: `$."<m1>"."<m2>"`.
#[must_use]
pub fn literal_jsonpath(members: &[AttributeName]) -> String {
    let mut jsonpath = String::from("$");
    for member in members {
        jsonpath.push_str(".\"");
        jsonpath.push_str(&escape_jsonpath_key(member.as_str()));
        jsonpath.push('"');
    }
    jsonpath
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::member_jsonpath::{expanded_jsonpath, expanded_member_jsonpath, literal_jsonpath, literal_member_jsonpath};
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use pretty_assertions::assert_eq;

    fn name(value: &str) -> AttributeName {
        value.parse().expect("valid attribute name")
    }

    /// Expansion turns the members of a structured value into IRI-keyed nodes,
    /// so each member hop steps over the values of the member before it.
    #[test]
    fn an_expanded_member_is_hopped_before_its_value_is_selected() {
        assert_eq!(
            expanded_jsonpath(&[name("https://example.com/city"), name("https://example.com/name")]),
            r#"$."https://example.com/city"[*]."https://example.com/name"[*]"#
        );
    }

    #[test]
    fn a_json_literal_member_is_reached_by_its_written_names() {
        assert_eq!(literal_jsonpath(&[name("value"), name("total")]), r#"$."value"."total""#);
    }

    /// A member expression over an array addresses no member, so every step
    /// before the last descends only through a member holding one value.
    #[test]
    fn an_expanded_member_path_steps_only_through_a_member_holding_one_value() {
        assert_eq!(
            expanded_member_jsonpath(&[name("https://example.com/city")]),
            r#"strict $."https://example.com/city""#
        );
        assert_eq!(
            expanded_member_jsonpath(&[name("https://example.com/a"), name("https://example.com/b"), name("https://example.com/c")]),
            r#"strict $."https://example.com/a" ? (@.size() == 1)[0]."https://example.com/b" ? (@.size() == 1)[0]."https://example.com/c""#
        );
    }

    #[test]
    fn a_json_literal_member_path_steps_through_objects_only() {
        assert_eq!(literal_member_jsonpath(&[name("value"), name("total")]), r#"strict $."value"."total""#);
    }
}
