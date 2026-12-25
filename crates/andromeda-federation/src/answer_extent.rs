//! Whether what a context source answered a read with is all it holds of it
//! (clauses 4.3.6.7, 6.3.10 and 6.3.17).

use crate::partial_page::PartialPage;
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;

/// How much of what it was asked a source answered, its answer reported with
/// `warnings` and cut short at `partial_pages`.
///
/// Every reason a source leaves something out without saying what is a clause
/// 6.3.17 warning: an error status, no answer, a cooldown it is held back by, a
/// page or an entity that does not read, a pointer that cannot be followed, a
/// cached answer, and whatever the source warned of itself. A 404 is none of
/// them. An answer to a temporal query that stops short leaves out the entities
/// without an instance before the cut, and says so by its range alone.
pub(crate) const fn answer_extent(warnings: &[NgsiLdWarning], partial_pages: &[PartialPage]) -> AnswerExtent {
    if warnings.is_empty() && partial_pages.is_empty() {
        AnswerExtent::InFull
    } else {
        AnswerExtent::InPart
    }
}

#[cfg(test)]
mod tests {
    use crate::{answer_extent::answer_extent, partial_page::PartialPage};
    use andromeda_entity_map::contribution::AnswerExtent;
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};

    #[test]
    fn an_answer_with_a_warning_or_a_cut_is_one_in_part() {
        let warning = NgsiLdWarning::new(WarnCode::MiscellaneousWarning, "no response");
        for (warnings, partial_pages, extent) in [
            (&[][..], &[][..], AnswerExtent::InFull),
            (&[warning], &[], AnswerExtent::InPart),
            (&[], &[PartialPage::Unranged], AnswerExtent::InPart),
        ] {
            pretty_assertions::assert_eq!(answer_extent(warnings, partial_pages), extent, "{warnings:?} {partial_pages:?}");
        }
    }
}
