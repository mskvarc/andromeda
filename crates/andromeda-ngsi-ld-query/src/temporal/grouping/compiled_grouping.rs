//! An `aggrGroupBy` grouping as a read evaluates it: its names expanded, and
//! what each key reads decided.

use crate::{
    filter::{
        instance_metadata::InstanceMetadata,
        language_matching::LanguageMatching,
        reading::{term_reading::TermReading, terminal::Terminal},
        value_path::ValuePath,
    },
    name_stage::{Expanded, Written},
    temporal::grouping::{entity_member::EntityMember, grouping_error::GroupingError, term_names::TermNames, time_bucket::TimeBucket},
};

/// The keys of a grouping, outermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledGrouping {
    /// The keys.
    keys: Vec<CompiledGroupKey>,
    /// The vocabulary terms the value keys group by their name.
    term_names: TermNames,
}

/// What one term of a grouping keys its groups by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledGroupKey {
    /// A structural entity or instance member.
    Member(EntityMember),
    /// The bucket the aggregated instance falls in by the instant it carries on
    /// the Temporal Property the term names.
    Bucket(TimeBucket),
    /// The value a path ends on in the instance of its attribute in effect at
    /// the aggregated instant.
    Value(Box<ValueKey>),
}

/// A key naming a value by its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueKey {
    /// The path as the clause 4.9 Query Term holding it alone reads it, so a
    /// group key and a filter reach the same target.
    pub reading: TermReading,
    /// The path as the client wrote it, which a refusal names.
    pub written: ValuePath<Written>,
}

impl CompiledGrouping {
    /// The grouping by `keys`, outermost first.
    #[must_use]
    pub fn new(keys: Vec<CompiledGroupKey>) -> CompiledGrouping {
        CompiledGrouping {
            keys,
            term_names: TermNames::default(),
        }
    }

    /// Group each term of `names` by its name too, together with every other
    /// value that reads as it does.
    pub fn by_name(&mut self, names: TermNames) {
        self.term_names.extend(names);
    }

    /// The vocabulary terms the value keys group by their name; every other one
    /// is grouped by its IRI.
    #[must_use]
    pub const fn term_names(&self) -> &TermNames {
        &self.term_names
    }

    /// The keys, outermost first.
    #[must_use]
    pub const fn keys(&self) -> &[CompiledGroupKey] {
        self.keys.as_slice()
    }

    /// The keys naming a value by its path, outermost first.
    pub fn value_keys(&self) -> impl Iterator<Item = &ValueKey> {
        self.keys.iter().filter_map(|key| match key {
            CompiledGroupKey::Value(key) => Some(key.as_ref()),
            CompiledGroupKey::Member(_) | CompiledGroupKey::Bucket(_) => None,
        })
    }

    /// Whether a key is the Scope in force at the aggregated instant.
    #[must_use]
    pub fn keys_on_the_scope(&self) -> bool {
        self.keys.contains(&CompiledGroupKey::Member(EntityMember::Scope))
    }

    /// Whether a key is what the Entity held at the aggregated instant, a value
    /// or its Scope: another part of the Entity may hold it, and with it another
    /// group.
    #[must_use]
    pub fn keys_on_what_was_in_effect(&self) -> bool {
        self.keys_on_the_scope() || self.value_keys().next().is_some()
    }
}

impl ValueKey {
    /// The key the client wrote as `written` and the request `@context`
    /// expands to `path`, its target language selecting languageMap keys by
    /// `matching`.
    ///
    /// # Errors
    ///
    /// Returns [`GroupingError::InstanceIdKey`] for a path ending on
    /// `instanceId`.
    pub fn new(written: ValuePath<Written>, path: &ValuePath<Expanded>, matching: LanguageMatching) -> Result<ValueKey, GroupingError> {
        let reading = TermReading::of_path(path, matching);
        if matches!(reading.terminal(), Terminal::InstanceMember(InstanceMetadata::InstanceId)) {
            return Err(GroupingError::InstanceIdKey(Box::new(written)));
        }
        Ok(ValueKey { reading, written })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        filter::{instance_metadata::InstanceMetadata, language_matching::LanguageMatching, reading::terminal::Terminal, value_path::ValuePath},
        name_stage::Written,
        temporal::grouping::{
            bucket_term::BucketTerm,
            compiled_grouping::{CompiledGroupKey, CompiledGrouping, ValueKey},
            entity_member::EntityMember,
            grouping_error::GroupingError,
            time_bucket::TimeBucket,
        },
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use pretty_assertions::assert_eq;

    /// The key written as `written`, whose names expand to those of `expanded`.
    fn key(written: &str, expanded: &str) -> Result<ValueKey, GroupingError> {
        let path = |text: &str| text.parse::<ValuePath<Written>>().expect("a value path");
        ValueKey::new(
            path(written),
            &path(expanded).into_expanded().expect("an absolute IRI"),
            LanguageMatching::TagEquality,
        )
    }

    const CITY: &str = "\"https://example.com/address\"[city]";

    #[test]
    fn a_key_reads_its_expanded_path_and_keeps_the_one_its_client_wrote() {
        let key = key("speed.unitCode", "\"https://example.com/speed\".\"https://uri.etsi.org/ngsi-ld/unitCode\"").expect("a key");
        assert_eq!(key.written.to_string(), "speed.unitCode");
        assert_eq!(key.reading.attribute().as_str(), "https://example.com/speed");
        assert_eq!(key.reading.terminal(), &Terminal::InstanceMember(InstanceMetadata::UnitCode));
    }

    /// Each instance has an identifier of its own, which no Query Term reads. A
    /// member before a group ends no path.
    #[test]
    fn a_path_ending_on_the_instance_id_is_no_key() {
        let instance_id = "\"https://example.com/zone\".\"https://uri.etsi.org/ngsi-ld/instanceId\"";
        let error = key("zone.instanceId", instance_id).expect_err("no key");
        assert!(
            matches!(&error, GroupingError::InstanceIdKey(written) if written.to_string() == "zone.instanceId"),
            "{error:?}"
        );
        assert!(key("zone.instanceId[x]", &format!("{instance_id}[x]")).is_ok());
    }

    #[test]
    fn only_a_path_is_a_value_key() {
        let street = CITY.replace("city", "street");
        let grouping = CompiledGrouping::new(vec![
            CompiledGroupKey::Member(EntityMember::UnitCode),
            CompiledGroupKey::Value(Box::new(key("address[city]", CITY).expect("a key"))),
            CompiledGroupKey::Bucket(TimeBucket {
                timeproperty: TimeProp::Observed,
                term: BucketTerm::Month,
            }),
            CompiledGroupKey::Value(Box::new(key("address[street]", &street).expect("a key"))),
        ]);
        let written: Vec<String> = grouping.value_keys().map(|key| key.written.to_string()).collect();
        assert_eq!(
            (grouping.keys().len(), written),
            (4, vec!["address[city]".to_owned(), "address[street]".to_owned()])
        );
    }

    /// A value and the Scope are what the Entity held at an instant; every other
    /// key is a fact of the aggregated instance or of the Entity.
    #[test]
    fn a_value_and_the_scope_are_what_was_in_effect() {
        let value = || CompiledGroupKey::Value(Box::new(key("address[city]", CITY).expect("a key")));
        let member = CompiledGroupKey::Member;
        for (keys, in_effect, scope) in [
            (vec![member(EntityMember::Scope)], true, true),
            (vec![member(EntityMember::Id), value()], true, false),
            (
                vec![
                    member(EntityMember::Id),
                    member(EntityMember::Type),
                    member(EntityMember::DatasetId),
                    member(EntityMember::UnitCode),
                ],
                false,
                false,
            ),
        ] {
            let grouping = CompiledGrouping::new(keys);
            assert_eq!(
                (grouping.keys_on_what_was_in_effect(), grouping.keys_on_the_scope()),
                (in_effect, scope),
                "{grouping:?}"
            );
        }
    }
}
