//! One term of an `aggrGroupBy` value: what it groups on.

use crate::{
    filter::value_path::ValuePath,
    name_stage::Written,
    query_text::unquoted_delimiter::split_once_unquoted,
    temporal::grouping::{bucket_term::BucketTerm, entity_member::EntityMember, group_key::GroupKey, grouping_error::GroupingError, time_bucket::TimeBucket},
};
use std::str::FromStr;

/// One term of an `aggrGroupBy` value, its attribute names as the client wrote
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupingTerm {
    /// A structural entity or instance member.
    Member(EntityMember),
    /// The value in effect at each instant of the attribute a clause 4.9
    /// `ValuePath` names.
    Value(ValuePath<Written>),
    /// The bucket the instant on one Temporal Property falls in.
    Bucket(TimeBucket),
}

impl FromStr for GroupingTerm {
    type Err = GroupingError;

    /// Parse one comma-delimited grouping term, whose bucket follows the first
    /// `;` outside a quoted name.
    ///
    /// # Errors
    ///
    /// Returns [`GroupingError`] when the term is empty, names an unknown
    /// bucket, puts one on another key than a Temporal Property or none on such
    /// a key, or carries a malformed key path.
    fn from_str(text: &str) -> Result<GroupingTerm, GroupingError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(GroupingError::EmptyTerm);
        }
        let (key_text, bucket) = match split_once_unquoted(text, ';') {
            Some((key_text, bucket_text)) => {
                let bucket = BucketTerm::from_str(bucket_text.trim()).map_err(GroupingError::InvalidBucket)?;
                (key_text.trim(), Some(bucket))
            }
            None => (text, None),
        };
        let key = key_text.parse::<GroupKey>().map_err(GroupingError::Key)?;
        let timeproperty = key.temporal_property();
        match (key, timeproperty, bucket) {
            (GroupKey::Member(_) | GroupKey::Path(_), Some(timeproperty), Some(term)) => Ok(GroupingTerm::Bucket(TimeBucket { timeproperty, term })),
            (GroupKey::Member(_) | GroupKey::Path(_), None, Some(term)) => Err(GroupingError::BucketOnNonTemporalKey(term)),
            (GroupKey::Path(path), Some(timeproperty), None) => Err(GroupingError::TimeKeyWithoutBucket {
                key: Box::new(path),
                timeproperty,
            }),
            (GroupKey::Path(path), None, None) => Ok(GroupingTerm::Value(path)),
            (GroupKey::Member(member), Some(_) | None, None) => Ok(GroupingTerm::Member(member)),
        }
    }
}
