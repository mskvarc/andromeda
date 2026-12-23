//! The bucket of one Temporal Property a grouping term cuts its groups by.

use crate::temporal::grouping::bucket_term::BucketTerm;
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;

/// A bucket and the Temporal Property (clause 4.8) whose instants it holds.
///
/// The property is the one the term names, whatever Temporal Property the
/// query selects its instances by, and an instance carrying no instant on it
/// is in no bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeBucket {
    /// The Temporal Property the instants are read from.
    pub timeproperty: TimeProp,
    /// How the instants are truncated or folded.
    pub term: BucketTerm,
}
