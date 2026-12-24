//! What bounds the targets the hops of one filter have the context sources asked
//! for (clause 4.12): their number, and the listing they are read from.

use crate::query::EntityQueryService;
use andromeda_federation::result_budget::ResultBudgetExceeded;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use std::{num::NonZeroU32, ops::ControlFlow};

/// The most targets one request gathers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TargetLimit(NonZeroU32);

/// Where a listing of targets has got to.
#[derive(Debug)]
pub(crate) struct ListingPages {
    /// The most targets it may come to.
    limit: TargetLimit,
    /// The object the page being read starts at, `None` for the first page.
    start: Option<Uri>,
}

impl TargetLimit {
    /// Admit `count` targets.
    ///
    /// # Errors
    ///
    /// Returns [`ResultBudgetExceeded`] when they are more than the limit.
    pub(crate) fn admit(self, count: usize) -> Result<(), ResultBudgetExceeded> {
        if u32::try_from(count).is_ok_and(|count| count <= self.0.get()) {
            Ok(())
        } else {
            Err(self.exceeded())
        }
    }

    /// The refusal of more targets than the limit.
    const fn exceeded(self) -> ResultBudgetExceeded {
        ResultBudgetExceeded::DistinctEntities { maximum: self.0 }
    }
}

impl ListingPages {
    /// The first page of a listing of targets within `limit`.
    pub(crate) const fn within(limit: TargetLimit) -> ListingPages {
        ListingPages { limit, start: None }
    }

    /// The object the page to read starts at.
    pub(crate) const fn start(&self) -> Option<&Uri> {
        self.start.as_ref()
    }

    /// Turn to the page at `continues_from`, the listing holding `asked_for`
    /// targets to ask for so far, and break after the last page.
    ///
    /// # Errors
    ///
    /// Returns [`ResultBudgetExceeded`] when the targets pass the limit.
    pub(crate) fn turn(&mut self, asked_for: usize, continues_from: Option<Uri>) -> Result<ControlFlow<()>, ResultBudgetExceeded> {
        self.limit.admit(asked_for)?;
        match continues_from {
            None => Ok(ControlFlow::Break(())),
            // A page that ends in the object it started at holds that object
            // alone, declared in more ways than one page reads.
            next if next == self.start => Err(self.limit.exceeded()),
            next => {
                self.start = next;
                Ok(ControlFlow::Continue(()))
            }
        }
    }
}

impl EntityQueryService {
    /// The most targets the hops of one filter may have the context sources asked
    /// for.
    pub(crate) fn target_limit(&self) -> TargetLimit {
        TargetLimit(self.remote_linked.as_ref().map_or(NonZeroU32::MIN, |remote| remote.target_limit()))
    }
}

#[cfg(test)]
mod tests {
    use crate::query::target_limit::{ListingPages, TargetLimit};
    use andromeda_ngsi_ld_lexicon::uri::Uri;
    use std::{num::NonZeroU32, ops::ControlFlow};

    /// A listing goes on from page to page up to the limit, and one whose page
    /// ends where it started passes any.
    #[test]
    fn a_listing_ends_after_its_last_page_or_past_the_limit() {
        let at = |uri: &str| -> Option<Uri> { Some(uri.parse().expect("a URI")) };
        let mut pages = ListingPages::within(TargetLimit(NonZeroU32::MIN));
        pretty_assertions::assert_eq!(pages.turn(1, at("urn:r:2")).expect("within the limit"), ControlFlow::Continue(()));
        pretty_assertions::assert_eq!(pages.start(), at("urn:r:2").as_ref());
        assert!(pages.turn(1, at("urn:r:2")).is_err());
        assert!(pages.turn(2, None).is_err());
        pretty_assertions::assert_eq!(pages.turn(1, None).expect("within the limit"), ControlFlow::Break(()));
    }
}
