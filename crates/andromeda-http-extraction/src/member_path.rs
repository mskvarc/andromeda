//! The path of the member a request body failed to decode at.
//!
//! A body is decoded through the terms of its context, and a decoding that
//! retraces a failure tracks the path twice: beneath the reading, with each
//! member named as the client wrote it, as deep as the decoding read the text
//! itself, and above the reading, with each member named as the core member it
//! was read as, down to the value that failed. A value read apart from the
//! text (the element of a `@set` term, the values of a map term, the value the
//! JSON-LD processor read a member under a term redefining a core term as) is
//! seen above the reading alone, so the path names each member as written as
//! deep as the text was read, and as the core member below that.

use serde_path_to_error::{Path, Segment};
use std::fmt;

/// The path of the member a decoding failed at.
#[derive(Debug, Clone)]
pub struct MemberPath(Vec<Segment>);

impl MemberPath {
    /// The members `written` names as the client wrote them, followed by
    /// those `read` names below the deepest of them.
    #[must_use]
    pub fn joined(written: &Path, read: &Path) -> MemberPath {
        let depth = written.iter().len();
        MemberPath(written.iter().chain(read.iter().skip(depth)).cloned().collect())
    }

    /// Whether the path names no member, the document as a whole failing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

// Hand-written: the segments are joined the way `serde_path_to_error` writes a
// path (a dot before a member, none before an index), which no derive spells.
impl fmt::Display for MemberPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return formatter.write_str(".");
        }
        let mut separator = "";
        for segment in &self.0 {
            match segment {
                Segment::Seq { .. } => {}
                Segment::Map { .. } | Segment::Enum { .. } | Segment::Unknown => formatter.write_str(separator)?,
            }
            write!(formatter, "{segment}")?;
            separator = ".";
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::member_path::MemberPath;
    use serde::de::DeserializeOwned;
    use serde_path_to_error::Path;
    use std::collections::HashMap;

    /// The path `serde_path_to_error` tracks to the failure of decoding
    /// `text` as a `T`.
    fn failing_path<T: DeserializeOwned>(text: &str) -> Path {
        let mut reader = serde_json::Deserializer::from_str(text);
        serde_path_to_error::deserialize::<_, T>(&mut reader)
            .err()
            .map(|failure| failure.path().clone())
            .expect("the text does not decode")
    }

    #[test]
    fn the_written_members_are_followed_by_the_read_ones_below_them() {
        let written = failing_path::<HashMap<String, Vec<u8>>>(r#"{"its": [1, "x"]}"#);
        let read = failing_path::<HashMap<String, Vec<HashMap<String, u8>>>>(r#"{"items": [{}, {"expiresAt": "x"}]}"#);
        pretty_assertions::assert_eq!(MemberPath::joined(&written, &read).to_string(), "its[1].expiresAt");
        pretty_assertions::assert_eq!(MemberPath::joined(&read, &written).to_string(), "items[1].expiresAt");
    }

    #[test]
    fn a_path_naming_no_member_is_the_document() {
        let root = failing_path::<HashMap<String, u8>>("[1]");
        let read = failing_path::<HashMap<String, u8>>(r#"{"expiresAt": "x"}"#);
        assert!(MemberPath::joined(&root, &root).is_empty());
        pretty_assertions::assert_eq!(MemberPath::joined(&root, &root).to_string(), ".");
        pretty_assertions::assert_eq!(MemberPath::joined(&root, &read).to_string(), "expiresAt");
    }
}
