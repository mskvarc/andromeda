//! A whole `aggrGroupBy` value: its grouping terms, outermost first.

use crate::{
    filter::{language_targeting::LanguageTargeting, value_path::ValuePath},
    name_stage::Written,
    query_text::unquoted_delimiter::split_unquoted,
    temporal::grouping::{entity_member::EntityMember, grouping_error::GroupingError, grouping_term::GroupingTerm},
};
use std::str::FromStr;

/// A parsed `aggrGroupBy` value: one or more nested grouping terms, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregationGrouping(pub Vec<GroupingTerm>);

impl AggregationGrouping {
    /// The grouping terms, outermost first.
    #[must_use]
    pub fn terms(&self) -> &[GroupingTerm] {
        &self.0
    }

    /// The paths of the terms that key on the value in effect of an attribute,
    /// outermost first.
    pub fn value_keys(&self) -> impl Iterator<Item = &ValuePath<Written>> {
        self.0.iter().filter_map(|term| match term {
            GroupingTerm::Value(path) => Some(path),
            GroupingTerm::Member(_) | GroupingTerm::Bucket(_) => None,
        })
    }

    /// Whether a term keys on the Scope in force.
    #[must_use]
    pub fn keys_on_the_scope(&self) -> bool {
        self.0.contains(&GroupingTerm::Member(EntityMember::Scope))
    }

    /// Admit the target languages the paths name under `level`, as the `q` of
    /// the request is.
    ///
    /// # Errors
    ///
    /// Returns [`GroupingError::KeyNotAdmitted`] for a full language tag or an
    /// extended range below the level that admits it.
    pub fn admit(&self, level: LanguageTargeting) -> Result<(), GroupingError> {
        self.value_keys().try_for_each(|path| {
            level.admit_path(path).map_err(|source| GroupingError::KeyNotAdmitted {
                key: Box::new(path.clone()), // clone: the refusal outlives the grouping it names a key of
                source,
            })
        })
    }
}

impl FromStr for AggregationGrouping {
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
    /// term, names an unknown bucket, buckets a non-temporal key, names a
    /// Temporal Property without a bucket, or carries a malformed key path.
    fn from_str(raw: &str) -> Result<AggregationGrouping, GroupingError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(GroupingError::Empty);
        }
        let terms = split_unquoted(raw, ',').map(str::parse::<GroupingTerm>).collect::<Result<Vec<_>, _>>()?;
        Ok(AggregationGrouping(terms))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        filter::{filter_error::FilterError, language_targeting::LanguageTargeting},
        temporal::grouping::{
            aggregation_grouping::AggregationGrouping,
            bucket_term::BucketTerm,
            entity_member::EntityMember,
            grouping_error::GroupingError,
            grouping_term::GroupingTerm,
            time_bucket::TimeBucket,
        },
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;

    fn parse(raw: &str) -> AggregationGrouping {
        raw.parse::<AggregationGrouping>().expect("a well-formed aggrGroupBy value")
    }

    #[test]
    fn a_bare_member_parses_to_one_member_term() {
        let grouping = parse("datasetId");
        assert_eq!(grouping.terms(), [GroupingTerm::Member(EntityMember::DatasetId)]);
    }

    #[test]
    fn only_an_attribute_without_a_bucket_keys_on_its_value() {
        let grouping = parse("zone,unitCode,observedAt;month,driver");
        let attributes: Vec<&str> = grouping.value_keys().map(|path| path.attribute.as_str()).collect();
        assert_eq!(attributes, ["zone", "driver"]);
    }

    /// The Scope is a member of the Entity by its bare name alone.
    #[test]
    fn only_the_bare_name_of_the_scope_keys_on_the_scope_in_force() {
        for (raw, keyed) in [("scope", true), ("zone,scope", true), ("zone,type", false), ("scope.zone", false)] {
            assert_eq!(parse(raw).keys_on_the_scope(), keyed, "{raw}");
        }
    }

    /// The bucket of `term` over the instants of `timeproperty`.
    fn bucket(timeproperty: TimeProp, term: BucketTerm) -> GroupingTerm {
        GroupingTerm::Bucket(TimeBucket { timeproperty, term })
    }

    #[test]
    fn a_bucket_holds_the_instants_of_the_temporal_property_its_key_names() {
        for (raw, term) in [
            ("observedAt;month", bucket(TimeProp::Observed, BucketTerm::Month)),
            ("createdAt;year", bucket(TimeProp::Created, BucketTerm::Year)),
            ("modifiedAt;hourOfDay", bucket(TimeProp::Modified, BucketTerm::HourOfDay)),
            ("deletedAt;day", bucket(TimeProp::Deleted, BucketTerm::Day)),
        ] {
            assert_eq!(parse(raw).terms(), [term], "{raw}");
        }
    }

    /// Clause 4.5.1 bars the name of a Temporal Property as an Attribute name,
    /// so one names a group with a bucket alone, on its own and beside other
    /// terms. Below an attribute it names a member of that attribute.
    #[test]
    fn a_temporal_property_without_a_bucket_is_refused_by_its_name() {
        for (raw, named) in [
            ("observedAt", TimeProp::Observed),
            ("\"observedAt\"", TimeProp::Observed),
            ("createdAt", TimeProp::Created),
            ("modifiedAt", TimeProp::Modified),
            ("deletedAt", TimeProp::Deleted),
            ("unitCode,observedAt", TimeProp::Observed),
            ("createdAt,observedAt;month", TimeProp::Created),
        ] {
            let error = raw.parse::<AggregationGrouping>().expect_err("a time key takes a bucket");
            assert!(
                matches!(&error, GroupingError::TimeKeyWithoutBucket { key, timeproperty } if *timeproperty == named && key.attribute.as_str() == named.to_string()),
                "{raw}: {error:?}"
            );
        }
        assert!(matches!(parse("address.observedAt").terms(), [GroupingTerm::Value(_)]));
    }

    #[test]
    fn a_comma_nests_terms_in_written_order() {
        let grouping = parse("zone,vehicleType");
        assert_eq!(grouping.terms().len(), 2);
        assert!(matches!(&grouping.terms()[0], GroupingTerm::Value(path) if path.attribute.as_str() == "zone"));
        assert!(matches!(&grouping.terms()[1], GroupingTerm::Value(path) if path.attribute.as_str() == "vehicleType"));
    }

    #[test]
    fn a_comma_or_a_semicolon_inside_a_quoted_name_stays_in_the_key() {
        let grouping = parse(r#""urn:x:(a,b)", "urn:x:a;b",observedAt;month"#);
        assert_eq!(grouping.terms().len(), 3);
        assert!(matches!(&grouping.terms()[0], GroupingTerm::Value(path) if path.attribute.as_str() == "urn:x:(a,b)"));
        assert!(matches!(&grouping.terms()[1], GroupingTerm::Value(path) if path.attribute.as_str() == "urn:x:a;b"));
        assert_eq!(grouping.terms()[2], bucket(TimeProp::Observed, BucketTerm::Month));
    }

    #[test]
    fn clause_4_9_value_paths_parse_as_value_keys() {
        for text in ["address[city]", "refDevice.category"] {
            let grouping = parse(text);
            assert!(matches!(grouping.terms()[0], GroupingTerm::Value(_)), "{text}");
        }
    }

    #[test]
    fn an_unknown_bucket_token_is_rejected() {
        let error = "speed;bogus".parse::<AggregationGrouping>().expect_err("bogus is no bucket");
        assert!(matches!(error, GroupingError::InvalidBucket(_)), "got {error:?}");
    }

    #[test]
    fn a_bucket_on_a_non_temporal_key_is_rejected() {
        let error = "speed;month".parse::<AggregationGrouping>().expect_err("speed is not temporal");
        assert!(matches!(error, GroupingError::BucketOnNonTemporalKey(_)), "got {error:?}");
        let error = "datasetId;month".parse::<AggregationGrouping>().expect_err("datasetId is not temporal");
        assert!(matches!(error, GroupingError::BucketOnNonTemporalKey(_)), "got {error:?}");
    }

    #[test]
    fn empty_and_trailing_comma_values_are_rejected() {
        assert!(matches!("".parse::<AggregationGrouping>(), Err(GroupingError::Empty)));
        assert!(matches!("   ".parse::<AggregationGrouping>(), Err(GroupingError::Empty)));
        assert!(matches!("zone,".parse::<AggregationGrouping>(), Err(GroupingError::EmptyTerm)));
        assert!(matches!(",zone".parse::<AggregationGrouping>(), Err(GroupingError::EmptyTerm)));
        assert!(matches!("zone,,type".parse::<AggregationGrouping>(), Err(GroupingError::EmptyTerm)));
    }

    /// A key names a target language at the level a `q` may name it at, and a
    /// refusal names the key.
    #[test]
    fn a_target_language_is_admitted_at_the_level_q_admits_it_at() {
        let every = [
            LanguageTargeting::Specification,
            LanguageTargeting::LanguageTags,
            LanguageTargeting::LanguageRanges,
        ];
        for (raw, admitting) in [
            ("label[en]", 3),
            ("address[city]", 3),
            ("label[*]", 3),
            ("label[en-GB]", 2),
            ("label[de-*-DE]", 1),
        ] {
            let admitted = every.into_iter().filter(|level| parse(raw).admit(*level).is_ok()).count();
            assert_eq!(admitted, admitting, "{raw}");
        }
        let error = parse("zone,label[en-GB]").admit(LanguageTargeting::Specification).expect_err("a full tag");
        assert!(
            matches!(&error, GroupingError::KeyNotAdmitted { key, source: FilterError::LanguageTagNotAdmitted(_) } if key.to_string() == "label[en-GB]"),
            "{error:?}"
        );
    }
}
