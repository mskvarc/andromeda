//! Why an `aggrGroupBy` value is refused.

use crate::{
    filter::{filter_error::FilterError, value_path::ValuePath},
    name_stage::Written,
    temporal::grouping::bucket_term::BucketTerm,
};
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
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
    /// A grouping key is a clause 4.8 Temporal Property without a bucket.
    ///
    /// Clause 4.5.1 bars its name as an Attribute name, so nothing holds a value
    /// in effect under it, and a group for each instant would be the history
    /// itself.
    #[error("key '{key}' is a temporal property and takes a bucket, as in '{timeproperty};month'")]
    TimeKeyWithoutBucket {
        /// The key, as the client wrote it.
        key: Box<ValuePath<Written>>,
        /// The Temporal Property it names.
        timeproperty: TimeProp,
    },
    /// A grouping key starts at a member NGSI-LD defines for itself.
    ///
    /// Clause 4.5.1 bars the terms the Core `@context` defines as non-reified
    /// Properties as Attribute names, so nothing holds a value under the key.
    #[error("key '{0}' starts at a member the NGSI-LD core @context defines for itself, which is no attribute")]
    ReservedKey(Box<ValuePath<Written>>),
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
