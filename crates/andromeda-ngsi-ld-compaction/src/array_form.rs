//! Whether the values written under a key stay an array when there is only
//! one.
//!
//! A term's container and the compaction options decide it once per key
//! (JSON-LD 1.1 API section 6.1, the steps that add a compacted item under its
//! key), and the add-value rule of section 9.4 applies it to every value added.

use derive_more::IsVariant;

/// How the values written under one key are held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, IsVariant)]
pub(crate) enum ArrayForm {
    /// The values stay an array even when there is only one.
    Kept,
    /// A single value is written as itself.
    Collapsed,
}

impl From<bool> for ArrayForm {
    /// The form for the answer of a library function that says whether the
    /// values stay an array; no derive reads a `bool` into an enum.
    fn from(kept: bool) -> ArrayForm {
        if kept { ArrayForm::Kept } else { ArrayForm::Collapsed }
    }
}

#[cfg(test)]
mod tests {
    use crate::array_form::ArrayForm;

    #[test]
    fn the_library_answer_selects_the_form() {
        pretty_assertions::assert_eq!(ArrayForm::from(true), ArrayForm::Kept);
        pretty_assertions::assert_eq!(ArrayForm::from(false), ArrayForm::Collapsed);
    }
}
