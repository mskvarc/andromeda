//! The text a JSON body holds at one place, byte for byte as received, for a test whose subject is the spelling of a
//! JSON literal there: the client's model reads a literal into a tree of its own and prints it again, so the escapes a
//! broker wrote never reach a test through it.

use sonic_rs::PointerNode;

/// The text `body` holds at `path`, the keys and array indexes that lead to it, as received.
///
/// # Errors
///
/// Returns the reader's error when `body` is no JSON or holds nothing at `path`.
pub fn received_text(body: &[u8], path: &[PointerNode]) -> Result<String, sonic_rs::Error> {
    sonic_rs::get_from_slice(body, path).map(|value| value.as_raw_str().to_owned())
}

#[cfg(test)]
mod tests {
    use crate::received_text::received_text;
    use googletest::prelude::*;
    use sonic_rs::pointer;

    #[gtest]
    fn the_text_at_a_place_is_the_text_as_received() -> Result<()> {
        let body = br#"{"data": [{"a": {"json": {"k" : "a\/b"}}}]}"#;
        expect_that!(received_text(body, &pointer!["data", 0, "a", "json"])?, eq(r#"{"k" : "a\/b"}"#));
        Ok(())
    }

    #[gtest]
    fn a_place_the_body_lacks_is_refused() {
        expect_that!(received_text(b"{}", &pointer!["a"]), err(anything()));
    }
}
