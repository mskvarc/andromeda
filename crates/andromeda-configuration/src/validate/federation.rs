//! The `[federation]` rules.

use crate::{
    schema::federation::cooldown::CooldownMode,
    validate::{
        bound::Relation,
        choice_value::ChoiceValue,
        compound_rule::{CompoundRule, Condition, Obligation},
        config_key::ConfigKey,
        rule::{Limit, Rule},
    },
};

/// Connecting to a source and a forwarded request each need a positive
/// deadline, and the request deadline includes connecting, so a connect
/// deadline past it would never be the one that ends a wait. An answer needs a
/// positive ceiling and a cache of them room, and the answers held at once must
/// have room for the largest, or that one could never be read. Every distinct
/// entity a source answers is a row it sent, so a row ceiling below the entity
/// limit would refuse a query the entity limit admits.
pub(crate) fn rules() -> impl Iterator<Item = Rule> {
    [
        Rule::Positive(ConfigKey::FederationForwardingConnectTimeout),
        Rule::Positive(ConfigKey::FederationForwardingRequestTimeout),
        Rule::Ordered {
            key: ConfigKey::FederationForwardingConnectTimeout,
            relation: Relation::AtMost,
            limit: Limit::Key(ConfigKey::FederationForwardingRequestTimeout),
        },
        Rule::Positive(ConfigKey::FederationForwardingMaxAnswerBody),
        Rule::Ordered {
            key: ConfigKey::FederationForwardingMaxAnswersInFlight,
            relation: Relation::AtLeast,
            limit: Limit::Key(ConfigKey::FederationForwardingMaxAnswerBody),
        },
        Rule::Positive(ConfigKey::FederationResponseCacheMaxSize),
        Rule::Ordered {
            key: ConfigKey::FederationQueryMaxSourceRows,
            relation: Relation::AtLeast,
            limit: Limit::Key(ConfigKey::FederationQueryMaxEntities),
        },
    ]
    .into_iter()
}

/// A cooldown that holds sources back needs a hold to start from, and one
/// that doubles a cap it can start below. A disabled cooldown reads neither
/// key, and a constant one never grows to its cap. A ceiling past the address
/// width would admit every answer, and a budget past it would hold every one.
pub(crate) const COMPOUND_RULES: [CompoundRule; 3] = [
    CompoundRule {
        statement: "It must fit the platform's address width.",
        when: &[],
        then: &[
            Obligation::FitsAddressWidth(ConfigKey::FederationForwardingMaxAnswerBody),
            Obligation::FitsAddressWidth(ConfigKey::FederationForwardingMaxAnswersInFlight),
        ],
    },
    CompoundRule {
        statement: "With `federation.cooldown.mode` other than `\"disabled\"`, `federation.cooldown.retry_interval` is above zero.",
        when: &[Condition::IsNot {
            key: ConfigKey::FederationCooldownMode,
            choice: ChoiceValue::Cooldown(CooldownMode::Disabled),
        }],
        then: &[Obligation::Holds(Rule::Positive(ConfigKey::FederationCooldownRetryInterval))],
    },
    CompoundRule {
        statement: "With `federation.cooldown.mode` at `\"exponential\"`, `federation.cooldown.max_retry_interval` is at least `federation.cooldown.retry_interval`.",
        when: &[Condition::Is {
            key: ConfigKey::FederationCooldownMode,
            choices: &[ChoiceValue::Cooldown(CooldownMode::Exponential)],
        }],
        then: &[Obligation::Holds(Rule::Ordered {
            key: ConfigKey::FederationCooldownMaxRetryInterval,
            relation: Relation::AtLeast,
            limit: Limit::Key(ConfigKey::FederationCooldownRetryInterval),
        })],
    },
];

#[cfg(test)]
mod tests {
    use crate::{
        broker_config::BrokerConfig,
        human_byte_size::HumanByteSize,
        human_duration::HumanDuration,
        schema::federation::cooldown::CooldownMode,
        validate::{
            address_width::AddressWidth,
            bound::{Bound, Quantity, Relation},
            config_key::ConfigKey,
            rule_tests::{assert_accepted, assert_positive_duration, compound_refusals, refusals},
            violation::ConfigurationViolation,
        },
    };
    use pretty_assertions::assert_eq;
    use std::{num::NonZeroU32, time::Duration};

    #[test]
    fn a_zero_connect_timeout_is_refused() {
        assert_positive_duration(
            |config, value| config.federation.forwarding.connect_timeout = value,
            ConfigKey::FederationForwardingConnectTimeout,
        );
    }

    /// A zero request deadline is also below the connect deadline it must
    /// cover.
    #[test]
    fn a_zero_request_timeout_is_refused_with_the_connect_timeout_it_must_cover() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.request_timeout = HumanDuration::from_secs(0);
        assert_eq!(
            refusals(&config),
            [
                ConfigurationViolation::Zero {
                    key: ConfigKey::FederationForwardingRequestTimeout
                },
                ConfigurationViolation::OutOfRange {
                    key: ConfigKey::FederationForwardingConnectTimeout,
                    value: Quantity::Duration(Duration::from_secs(3)),
                    relation: Relation::AtMost,
                    bound: Bound::setting(ConfigKey::FederationForwardingRequestTimeout, Duration::ZERO),
                },
            ]
        );
        config.federation.forwarding.request_timeout = HumanDuration::from_secs(3);
        assert_accepted(&config);
    }

    #[test]
    fn a_connect_timeout_past_the_request_timeout_is_refused_and_an_equal_one_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.connect_timeout = HumanDuration::from_millis(5_001);
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::FederationForwardingConnectTimeout,
                value: Quantity::Duration(Duration::from_millis(5_001)),
                relation: Relation::AtMost,
                bound: Bound::setting(ConfigKey::FederationForwardingRequestTimeout, Duration::from_secs(5)),
            }]
        );
        config.federation.forwarding.connect_timeout = HumanDuration::from_secs(5);
        assert_accepted(&config);
    }

    #[test]
    fn a_forwarded_request_timeout_at_the_request_deadline_is_refused_and_one_below_it_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.request_timeout = HumanDuration::from_secs(30);
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::FederationForwardingRequestTimeout,
                value: Quantity::Duration(Duration::from_secs(30)),
                relation: Relation::Below,
                bound: Bound::setting(ConfigKey::RequestLimitsTimeout, Duration::from_secs(30)),
            }]
        );
        config.federation.forwarding.request_timeout = HumanDuration::from_millis(29_999);
        assert_accepted(&config);
    }

    /// The largest answer read must fit the answers held at once, or it could
    /// never be read.
    #[test]
    fn an_answer_budget_below_the_answer_ceiling_is_refused_and_one_at_it_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.max_answer_body = HumanByteSize::mib(300);
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::FederationForwardingMaxAnswersInFlight,
                value: Quantity::Bytes(256 << 20),
                relation: Relation::AtLeast,
                bound: Bound::setting(ConfigKey::FederationForwardingMaxAnswerBody, Quantity::Bytes(300 << 20)),
            }]
        );
        config.federation.forwarding.max_answers_in_flight = HumanByteSize::mib(300);
        assert_accepted(&config);
    }

    #[test]
    fn a_zero_answer_ceiling_or_cache_size_is_refused_and_one_byte_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.max_answer_body = HumanByteSize::b(0);
        config.federation.response_cache.max_size = HumanByteSize::b(0);
        assert_eq!(
            refusals(&config),
            [
                ConfigurationViolation::Zero {
                    key: ConfigKey::FederationForwardingMaxAnswerBody
                },
                ConfigurationViolation::Zero {
                    key: ConfigKey::FederationResponseCacheMaxSize
                },
            ]
        );
        config.federation.forwarding.max_answer_body = HumanByteSize::b(1);
        config.federation.response_cache.max_size = HumanByteSize::b(1);
        assert_accepted(&config);
    }

    #[test]
    fn an_answer_size_past_a_32_bit_address_width_is_refused_and_one_within_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.forwarding.max_answer_body = HumanByteSize::gib(5);
        config.federation.forwarding.max_answers_in_flight = HumanByteSize::gib(5);
        let refused = [ConfigKey::FederationForwardingMaxAnswerBody, ConfigKey::FederationForwardingMaxAnswersInFlight]
            .map(|key| ConfigurationViolation::ExceedsAddressWidth { key, bytes: 5 << 30 });
        assert_eq!(compound_refusals(&config, AddressWidth::new(32)), refused);
        assert_eq!(compound_refusals(&config, AddressWidth::new(64)), []);
        assert_eq!(compound_refusals(&BrokerConfig::local(), AddressWidth::new(32)), []);
    }

    #[test]
    fn a_source_row_ceiling_below_the_entity_limit_is_refused_and_an_equal_one_accepted() {
        let mut config = BrokerConfig::local();
        config.federation.query.max_entities = NonZeroU32::new(500).expect("positive");
        config.federation.query.max_source_rows = NonZeroU32::new(499).expect("positive");
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::FederationQueryMaxSourceRows,
                value: Quantity::Count(499),
                relation: Relation::AtLeast,
                bound: Bound::setting(ConfigKey::FederationQueryMaxEntities, 500_u64),
            }]
        );
        config.federation.query.max_source_rows = NonZeroU32::new(500).expect("positive");
        assert_accepted(&config);
    }

    #[test]
    fn a_zero_cooldown_hold_is_refused_unless_the_cooldown_is_disabled() {
        let mut config = BrokerConfig::local();
        config.federation.cooldown.retry_interval = HumanDuration::from_secs(0);
        assert_accepted(&config);
        for mode in [CooldownMode::Constant, CooldownMode::Exponential] {
            config.federation.cooldown.mode = mode;
            assert_eq!(
                refusals(&config),
                [ConfigurationViolation::Zero {
                    key: ConfigKey::FederationCooldownRetryInterval
                }],
                "{mode}"
            );
        }
    }

    #[test]
    fn a_cooldown_cap_below_its_first_hold_is_refused_only_when_holds_grow() {
        let mut config = BrokerConfig::local();
        config.federation.cooldown.retry_interval = HumanDuration::from_secs(10);
        config.federation.cooldown.max_retry_interval = HumanDuration::from_secs(9);
        config.federation.cooldown.mode = CooldownMode::Constant;
        assert_accepted(&config);
        config.federation.cooldown.mode = CooldownMode::Exponential;
        assert_eq!(
            refusals(&config),
            [ConfigurationViolation::OutOfRange {
                key: ConfigKey::FederationCooldownMaxRetryInterval,
                value: Quantity::Duration(Duration::from_secs(9)),
                relation: Relation::AtLeast,
                bound: Bound::setting(ConfigKey::FederationCooldownRetryInterval, Duration::from_secs(10)),
            }]
        );
        config.federation.cooldown.max_retry_interval = HumanDuration::from_secs(10);
        assert_accepted(&config);
    }
}
