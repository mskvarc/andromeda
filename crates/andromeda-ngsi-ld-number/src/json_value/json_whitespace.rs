//! The whitespace IETF RFC 8259 section 2 allows around and between the
//! tokens of a JSON text: space, horizontal tab, line feed and carriage
//! return, and no other character.

/// Whether `character` is JSON whitespace.
#[must_use]
pub const fn is_json_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r')
}

/// `text` without the JSON whitespace around it; any other character around
/// it, a form feed or a no-break space among them, stays.
#[must_use]
pub fn without_surrounding_whitespace(text: &str) -> &str {
    text.trim_matches(is_json_whitespace)
}

#[cfg(test)]
mod tests {
    use crate::json_value::json_whitespace::without_surrounding_whitespace;

    #[test]
    fn only_the_four_json_whitespace_characters_are_left_out() {
        pretty_assertions::assert_eq!(
            [" \t\n\r{} \r\n\t ", "\u{c}1", "1\u{a0}", "\u{2003}[]", ""].map(without_surrounding_whitespace),
            ["{}", "\u{c}1", "1\u{a0}", "\u{2003}[]", ""]
        );
    }
}
