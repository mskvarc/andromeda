//! List settings set from the environment: the members a variable separates
//! by commas, for every list setting the configuration defines.

use crate::{
    address_rule::AddressRule,
    broker_config::BrokerConfig,
    load::{
        ENVIRONMENT_PREFIX,
        ListenerOverrides,
        layers,
        tests::{CONNECTION_VARIABLE, load_connected},
    },
    reference::schema_node::SchemaNode,
};
use pretty_assertions::assert_eq;
use serial_test::serial;
use sonic_rs::JsonValueTrait;

/// One address list: the variable that sets it, and where the loaded
/// configuration holds it.
struct AddressList {
    /// The variable that sets the list.
    variable: &'static str,
    /// The list in a loaded configuration.
    held: fn(&BrokerConfig) -> &[AddressRule],
}

const ADDRESS_LISTS: [AddressList; 6] = [
    AddressList {
        variable: "ANDROMEDA__JSONLD__FETCH__ALLOWED_ADDRESSES",
        held: |config| &config.jsonld.fetch.allowed_addresses,
    },
    AddressList {
        variable: "ANDROMEDA__JSONLD__FETCH__DENIED_ADDRESSES",
        held: |config| &config.jsonld.fetch.denied_addresses,
    },
    AddressList {
        variable: "ANDROMEDA__NOTIFICATIONS__DELIVERY__ALLOWED_ADDRESSES",
        held: |config| &config.notifications.delivery.allowed_addresses,
    },
    AddressList {
        variable: "ANDROMEDA__NOTIFICATIONS__DELIVERY__DENIED_ADDRESSES",
        held: |config| &config.notifications.delivery.denied_addresses,
    },
    AddressList {
        variable: "ANDROMEDA__FEDERATION__FORWARDING__ALLOWED_ADDRESSES",
        held: |config| &config.federation.forwarding.allowed_addresses,
    },
    AddressList {
        variable: "ANDROMEDA__FEDERATION__FORWARDING__DENIED_ADDRESSES",
        held: |config| &config.federation.forwarding.denied_addresses,
    },
];

/// The variable that sets the key at the dotted `path`.
fn variable_of(path: &str) -> String {
    format!("{ENVIRONMENT_PREFIX}{}", path.to_ascii_uppercase().replace('.', "__"))
}

fn rules(entries: &[&str]) -> Vec<AddressRule> {
    entries.iter().map(|entry| entry.parse().expect("an address rule")).collect()
}

#[test]
#[serial]
fn each_address_list_reads_every_member_its_variable_separates_by_commas() {
    for AddressList { variable, held } in ADDRESS_LISTS {
        for (written, members) in [
            ("10.2.0.0/24,10.3.0.17", ["10.2.0.0/24", "10.3.0.17"].as_slice()),
            ("10.3.0.17", ["10.3.0.17"].as_slice()),
        ] {
            let loaded = temp_env::with_var(variable, Some(written), || load_connected(None, ListenerOverrides::default()))
                .unwrap_or_else(|error| panic!("{variable}={written}: {error}"));
            assert_eq!(held(&loaded.config), rules(members).as_slice(), "{variable}={written}");
        }
    }
}

/// An empty variable spells the empty list, and a list setting that reads
/// only an array refuses it as a string, whatever members it holds.
#[test]
#[serial]
fn every_list_setting_reads_an_empty_variable_as_the_empty_list() {
    let paths = SchemaNode::configuration().expect("the schema reads").list_paths("");
    let variables: Vec<String> = paths.iter().map(|path| variable_of(path)).collect();
    for AddressList { variable, .. } in ADDRESS_LISTS {
        assert!(variables.iter().any(|listed| listed == variable), "{variable}: {variables:?}");
    }
    let local = BrokerConfig::local();
    let connection = local.database.direct_url();
    for (path, variable) in paths.iter().zip(&variables) {
        let config = temp_env::with_vars([(variable.as_str(), Some("")), (CONNECTION_VARIABLE, Some(connection.as_str()))], || {
            layers(None, ListenerOverrides::default())
                .extract::<BrokerConfig>()
                .map_err(|error| error.to_string())
        })
        .unwrap_or_else(|error| panic!("{variable}: {error}"));
        let written = sonic_rs::to_value(&config).expect("the configuration serializes");
        let segments: Vec<&str> = path.split('.').collect();
        assert_eq!(written.pointer(&segments), Some(&sonic_rs::json!([])), "{variable}");
    }
}
