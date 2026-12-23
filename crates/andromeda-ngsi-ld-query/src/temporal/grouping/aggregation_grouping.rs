//! A whole `aggrGroupBy` value: its grouping terms, outermost first.

use crate::{
    filter::value_path::ValuePath,
    name_stage::{NameStage, Written},
    query_text::unquoted_delimiter::split_unquoted,
    temporal::grouping::{group_key::GroupKey, grouping_error::GroupingError, grouping_term::GroupingTerm},
};
use std::str::FromStr;

/// A parsed `aggrGroupBy` value: one or more nested grouping terms, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregationGrouping<S: NameStage>(pub Vec<GroupingTerm<S>>);

impl<S: NameStage> AggregationGrouping<S> {
    /// The grouping terms, outermost first.
    #[must_use]
    pub fn terms(&self) -> &[GroupingTerm<S>] {
        &self.0
    }

    /// The paths of the terms that key on the value in effect of an attribute,
    /// outermost first. A bucketed path keys on the time axis instead.
    pub fn value_keys(&self) -> impl Iterator<Item = &ValuePath<S>> {
        self.0.iter().filter_map(|term| match (&term.key, term.bucket) {
            (GroupKey::Path(path), None) => Some(path),
            (GroupKey::Path(_), Some(_)) | (GroupKey::Member(_), _) => None,
        })
    }
}

impl FromStr for AggregationGrouping<Written> {
    type Err = GroupingError;

    /// Parse a whole `aggrGroupBy` value.
    ///
    /// Splits at each `,` outside a quoted name into terms (outermost first),
    /// then each term at its first `;` outside one into a key and an optional
    /// bucket, so a mark a quoted IRI holds stays in the key.
    ///
    /// # Errors
    ///
    /// Returns [`GroupingError`] when the value is empty, has an empty
    /// term, names an unknown bucket, buckets a non-temporal key, or carries a
    /// malformed key path.
    fn from_str(raw: &str) -> Result<AggregationGrouping<Written>, GroupingError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(GroupingError::Empty);
        }
        let terms = split_unquoted(raw, ',')
            .map(str::parse::<GroupingTerm<Written>>)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(AggregationGrouping(terms))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        name_stage::Written,
        temporal::grouping::{
            aggregation_grouping::AggregationGrouping,
            bucket_term::BucketTerm,
            entity_member::EntityMember,
            group_key::GroupKey,
            grouping_error::GroupingError,
        },
    };

    fn parse(raw: &str) -> AggregationGrouping<Written> {
        raw.parse::<AggregationGrouping<Written>>().expect("a well-formed aggrGroupBy value")
    }

    #[test]
    fn a_bare_member_parses_to_one_member_term() {
        let grouping = parse("datasetId");
        assert_eq!(grouping.terms().len(), 1);
        assert_eq!(grouping.terms()[0].key, GroupKey::Member(EntityMember::DatasetId));
        assert_eq!(grouping.terms()[0].bucket, None);
    }

    #[test]
    fn only_an_attribute_without_a_bucket_keys_on_its_value() {
        let grouping = parse("zone,unitCode,observedAt;month,driver");
        let attributes: Vec<&str> = grouping.value_keys().map(|path| path.attribute.as_str()).collect();
        assert_eq!(attributes, ["zone", "driver"]);
    }

    #[test]
    fn a_temporal_key_carries_its_bucket() {
        let grouping = parse("observedAt;month");
        assert_eq!(grouping.terms()[0].bucket, Some(BucketTerm::Month));
        assert!(matches!(grouping.terms()[0].key, GroupKey::Path(_)));
    }

    #[test]
    fn a_comma_nests_terms_in_written_order() {
        let grouping = parse("zone,vehicleType");
        assert_eq!(grouping.terms().len(), 2);
        assert!(matches!(&grouping.terms()[0].key, GroupKey::Path(path) if path.attribute.as_str() == "zone"));
        assert!(matches!(&grouping.terms()[1].key, GroupKey::Path(path) if path.attribute.as_str() == "vehicleType"));
    }

    #[test]
    fn a_comma_or_a_semicolon_inside_a_quoted_name_stays_in_the_key() {
        let grouping = parse(r#""urn:x:(a,b)", "urn:x:a;b",observedAt;month"#);
        assert_eq!(grouping.terms().len(), 3);
        assert!(matches!(&grouping.terms()[0].key, GroupKey::Path(path) if path.attribute.as_str() == "urn:x:(a,b)"));
        assert!(matches!(&grouping.terms()[1].key, GroupKey::Path(path) if path.attribute.as_str() == "urn:x:a;b"));
        assert_eq!(grouping.terms()[1].bucket, None);
        assert_eq!(grouping.terms()[2].bucket, Some(BucketTerm::Month));
    }

    #[test]
    fn clause_4_9_value_paths_parse_as_value_keys() {
        for text in ["address[city]", "refDevice.category"] {
            let grouping = parse(text);
            assert!(matches!(grouping.terms()[0].key, GroupKey::Path(_)), "{text}");
        }
    }

    #[test]
    fn an_unknown_bucket_token_is_rejected() {
        let error = "speed;bogus".parse::<AggregationGrouping<Written>>().expect_err("bogus is no bucket");
        assert!(matches!(error, GroupingError::InvalidBucket(_)), "got {error:?}");
    }

    #[test]
    fn a_bucket_on_a_non_temporal_key_is_rejected() {
        let error = "speed;month".parse::<AggregationGrouping<Written>>().expect_err("speed is not temporal");
        assert!(matches!(error, GroupingError::BucketOnNonTemporalKey(_)), "got {error:?}");
        let error = "datasetId;month"
            .parse::<AggregationGrouping<Written>>()
            .expect_err("datasetId is not temporal");
        assert!(matches!(error, GroupingError::BucketOnNonTemporalKey(_)), "got {error:?}");
    }

    #[test]
    fn empty_and_trailing_comma_values_are_rejected() {
        assert!(matches!("".parse::<AggregationGrouping<Written>>(), Err(GroupingError::Empty)));
        assert!(matches!("   ".parse::<AggregationGrouping<Written>>(), Err(GroupingError::Empty)));
        assert!(matches!("zone,".parse::<AggregationGrouping<Written>>(), Err(GroupingError::EmptyTerm)));
        assert!(matches!(",zone".parse::<AggregationGrouping<Written>>(), Err(GroupingError::EmptyTerm)));
        assert!(matches!("zone,,type".parse::<AggregationGrouping<Written>>(), Err(GroupingError::EmptyTerm)));
    }

    #[test]
    fn a_cyclic_and_a_calendar_bucket_are_distinguished() {
        assert_eq!(parse("observedAt;hourOfDay").terms()[0].bucket, Some(BucketTerm::HourOfDay));
        assert_eq!(parse("observedAt;day").terms()[0].bucket, Some(BucketTerm::Day));
    }
}
