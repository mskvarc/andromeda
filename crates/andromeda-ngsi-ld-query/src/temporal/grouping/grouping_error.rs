//! Why an `aggrGroupBy` value is refused.

use crate::{
    filter::{filter_error::FilterError, value_path::ValuePath},
    name_stage::Written,
    temporal::grouping::bucket_term::BucketTerm,
};
use thiserror::Error;

/// An `aggrGroupBy` value the broker cannot group by.
#[derive(Debug, Error)]
pub enum GroupingError {
    /// The whole parameter was empty or blank.
    #[error("aggrGroupBy must name at least one grouping term")]
    Empty,
    /// A term between commas was empty (a leading, trailing or doubled comma).
    #[error("aggrGroupBy has an empty grouping term")]
    EmptyTerm,
    /// A grouping key was not a well-formed clause 4.9 `ValuePath`.
    #[error("invalid aggrGroupBy key: {0}")]
    Key(#[source] FilterError),
    /// A grouping key names a target language the broker does not admit.
    #[error("key '{key}': {source}")]
    KeyNotAdmitted {
        /// The key, as the client wrote it.
        key: Box<ValuePath<Written>>,
        /// Why the language is not admitted.
        #[source]
        source: FilterError,
    },
    /// A grouping key ends on `instanceId`, the identifier of the one instance
    /// that holds it, which no Query Term reads either.
    #[error("key '{0}' ends on 'instanceId', which names no group")]
    InstanceIdKey(Box<ValuePath<Written>>),
    /// A bucket modifier used an unknown token.
    #[error("invalid aggrGroupBy bucket: {0}")]
    InvalidBucket(#[source] strum::ParseError),
    /// A bucket modifier was attached to a key that is not a temporal property.
    ///
    /// A bucket truncates or folds a timestamp, so it is meaningful only on one
    /// of the clause 4.8 temporal properties; on any other key it names no
    /// value the bucket could apply to.
    #[error("aggrGroupBy bucket '{0}' is on a key that is not a temporal property: a bucket applies only to a temporal property")]
    BucketOnNonTemporalKey(BucketTerm),
}
