//! Who the Linked Entities of a join are read from (clauses 4.3.6.7 and 5.5.13).

/// Who holds the Linked Entities of a join, and whether a holder has the whole of one.
///
/// It is the [`LinkedScope`] of the operation once the default of the deployment has
/// decided what the operation leaves open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkedHolding {
    /// This broker alone counts. A Linked Entity stored here is joined as it is, and one
    /// that isn't stays the URI its Relationship names. No context source is asked, so
    /// none is reported either.
    Local,
    /// Each holder has it whole. One the local store holds is read there alone, and
    /// the holder of another resolves what it links to as well.
    Whole,
    /// Any holder may have a part of it. It is assembled from the parts of them all.
    Split,
}

/// Which holders of its Linked Entities an operation considers, as it says itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkedScope {
    /// This broker alone: "Context Source Registrations from the Context Registry will
    /// not be used" (clause 5.5.13).
    Local,
    /// The registered context sources beside this broker.
    Distributed {
        /// Its `splitEntities`, `None` to defer to the default of the deployment
        /// (clause 4.3.6.7).
        split_entities: Option<bool>,
    },
}

impl LinkedScope {
    /// The scope of an operation by its `local`, or the `localOnly` of a Subscription, and
    /// its `splitEntities`, which "does not apply" to a local one (Tables 5.2.12-1 and
    /// 5.2.23-1).
    #[must_use]
    pub const fn of_flags(local: Option<bool>, split_entities: Option<bool>) -> LinkedScope {
        match local {
            Some(true) => LinkedScope::Local,
            Some(false) | None => LinkedScope::Distributed { split_entities },
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::holding::LinkedScope;

    #[test]
    fn split_entities_does_not_apply_to_an_operation_limited_to_the_local_scope() {
        for split_entities in [None, Some(false), Some(true)] {
            pretty_assertions::assert_eq!(LinkedScope::of_flags(Some(true), split_entities), LinkedScope::Local);
            for local in [None, Some(false)] {
                pretty_assertions::assert_eq!(LinkedScope::of_flags(local, split_entities), LinkedScope::Distributed { split_entities });
            }
        }
    }
}
