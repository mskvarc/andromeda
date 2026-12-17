//! The character class of an HTTP `token` (RFC 9110 section 5.6.2, the grammar
//! of RFC 7230 section 3.2.6): the characters a field value carries outside a
//! quoted string and a comment.

/// Whether `character` is a `tchar`: an ASCII letter or digit, or one of
/// ``!#$%&'*+-.^_`|~``.
#[must_use]
pub const fn is_tchar(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(
            character,
            '!' | '#' | '$' | '%' | '&' | '\'' | '*' | '+' | '-' | '.' | '^' | '_' | '`' | '|' | '~'
        )
}

#[cfg(test)]
mod tests {
    use crate::http_token::is_tchar;

    /// RFC 9110 section 5.6.2:
    ///
    /// ```text
    /// tchar = "!" / "#" / "$" / "%" / "&" / "'" / "*" / "+" / "-" / "." /
    ///         "^" / "_" / "`" / "|" / "~" / DIGIT / ALPHA
    /// ```
    const TCHAR: &str = "!#$%&'*+-.^_`|~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

    #[test]
    fn a_character_is_a_token_character_exactly_when_rfc_9110_lists_it() {
        for character in '\u{0}'..='\u{7f}' {
            assert_eq!(is_tchar(character), TCHAR.contains(character), "U+{:04X}", u32::from(character));
        }
        for character in ['\u{e9}', '\u{df}', '\u{10000}'] {
            assert!(!is_tchar(character), "U+{:04X}", u32::from(character));
        }
    }
}
