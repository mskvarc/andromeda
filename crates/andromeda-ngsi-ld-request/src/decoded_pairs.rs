//! The pairs of a raw query string, as every reader of one sees them.
//!
//! The parameter sets are read by `pct`'s form deserializer from the same pairs, so what
//! checks a query string, digests it or forwards it never decodes a value differently from
//! what answers it.

use pct::form;
use std::borrow::Cow;

/// The names and values of `query`, decoded, in the order written (the WHATWG
/// `application/x-www-form-urlencoded` parser).
///
/// A `+` is a space, a `%` that starts no escape stays as it is, octets that are not UTF-8
/// become U+FFFD, and a name without a `=` has an empty value.
pub fn decoded_pairs(query: &str) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    form::parse(query).map(|(name, value)| (name.decode_utf8_lossy(), value.decode_utf8_lossy()))
}

#[cfg(test)]
mod tests {
    use crate::decoded_pairs::decoded_pairs;

    #[test]
    fn a_query_string_decodes_by_the_form_rules() {
        for (query, expected) in [
            ("q=a+b%2Bc", vec![("q", "a b+c")]),
            ("q=%C3%A9", vec![("q", "\u{e9}")]),
            ("q=%zz%", vec![("q", "%zz%")]),
            ("q=%FF", vec![("q", "\u{fffd}")]),
            ("a=b=c", vec![("a", "b=c")]),
            ("&&a&", vec![("a", "")]),
            ("a=1&b=2&a=3", vec![("a", "1"), ("b", "2"), ("a", "3")]),
            ("", vec![]),
        ] {
            let pairs: Vec<_> = decoded_pairs(query).collect();
            let pairs: Vec<_> = pairs.iter().map(|(name, value)| (name.as_ref(), value.as_ref())).collect();
            pretty_assertions::assert_eq!(pairs, expected, "{query}");
        }
    }
}
