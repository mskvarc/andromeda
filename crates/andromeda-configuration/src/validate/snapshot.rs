//! The `[snapshot]` rules.

use crate::validate::{
    bound::Relation,
    config_key::{ConfigKey, SnapshotKey},
    rule::{Limit, Rule},
};

/// Both lifetimes are positive and the default is one a client could ask for.
/// Preparation needs positive waits and cadences, and a storage quota of no
/// bytes would refuse every Snapshot.
pub(crate) fn rules() -> impl Iterator<Item = Rule> {
    [
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::DefaultLifetime)),
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::MaxLifetime)),
        Rule::Ordered {
            key: ConfigKey::Snapshot(SnapshotKey::DefaultLifetime),
            relation: Relation::AtMost,
            limit: Limit::Key(ConfigKey::Snapshot(SnapshotKey::MaxLifetime)),
        },
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::PreparationLeaseTimeout)),
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::PreparationRecoveryInterval)),
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::PreparationScopedOperationTimeout)),
        Rule::Positive(ConfigKey::Snapshot(SnapshotKey::MaxStoragePerTenant)),
    ]
    .into_iter()
}

#[cfg(test)]
mod tests {
    use crate::{
        broker_config::BrokerConfig,
        human_byte_size::HumanByteSize,
        human_duration::HumanDuration,
        schema::ceiling::Ceiling,
        validate::{
            bound::{Bound, Quantity, Relation},
            config_key::{ConfigKey, SnapshotKey},
            rule_tests::{assert_accepted, assert_positive_duration, refusals},
            violation::ConfigurationViolation,
        },
    };
    use pretty_assertions::assert_eq;
    use std::time::Duration;

    #[test]
    fn a_zero_default_lifetime_or_preparation_duration_is_refused() {
        assert_positive_duration(
            |config, value| config.snapshot.default_lifetime = value,
            ConfigKey::Snapshot(SnapshotKey::DefaultLifetime),
        );
        assert_positive_duration(
            |config, value| config.snapshot.preparation.lease_timeout = value,
            ConfigKey::Snapshot(SnapshotKey::PreparationLeaseTimeout),
        );
        assert_positive_duration(
            |config, value| config.snapshot.preparation.recovery_interval = value,
            ConfigKey::Snapshot(SnapshotKey::PreparationRecoveryInterval),
        );
        assert_positive_duration(
            |config, value| config.snapshot.preparation.scoped_operation_timeout = value,
            ConfigKey::Snapshot(SnapshotKey::PreparationScopedOperationTimeout),
        );
    }

    /// A zero maximum is also below the default it must not undercut.
    #[test]
    fn a_zero_max_lifetime_is_refused_with_the_default_it_must_hold() {
        let mut config = BrokerConfig::local();
        config.snapshot.max_lifetime = HumanDuration::from_secs(0);
        assert_eq!(
            refusals(&config),
            [
                ConfigurationViolation::Zero {
                    key: ConfigKey::Snapshot(SnapshotKey::MaxLifetime)
                },
                ConfigurationViolation::OutOfRange {
                    key: ConfigKey::Snapshot(SnapshotKey::DefaultLifetime),
                    value: Quantity::Duration(Duration::from_secs(3_600)),
                    relation: Relation::AtMost,
                    bound: Bound::setting(ConfigKey::Snapshot(SnapshotKey::MaxLifetime), Duration::ZERO),
                },
            ]
        );
    }

    #[test]
    fn a_default_lifetime_past_the_maximum_is_refused_and_an_equal_one_accepted() {
        let mut config = BrokerConfig::local();
        config.snapshot.max_lifetime = HumanDuration::from_secs(3_600);
        config.snapshot.default_lifetime = HumanDuration::from_millis(3_600_001);
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::Snapshot(SnapshotKey::DefaultLifetime),
                value: Quantity::Duration(Duration::from_millis(3_600_001)),
                relation: Relation::AtMost,
                bound: Bound::setting(ConfigKey::Snapshot(SnapshotKey::MaxLifetime), Duration::from_secs(3_600)),
            }]
        );
        config.snapshot.default_lifetime = HumanDuration::from_secs(3_600);
        assert_accepted(&config);
    }

    #[test]
    fn a_storage_quota_of_no_bytes_is_refused_and_one_byte_accepted() {
        let mut config = BrokerConfig::local();
        config.snapshot.quota.max_storage_per_tenant = Ceiling::At(HumanByteSize::b(0));
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::Zero {
                key: ConfigKey::Snapshot(SnapshotKey::MaxStoragePerTenant)
            }]
        );
        config.snapshot.quota.max_storage_per_tenant = Ceiling::At(HumanByteSize::b(1));
        assert_accepted(&config);
    }
}
