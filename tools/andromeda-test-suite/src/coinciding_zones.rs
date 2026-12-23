//! The zones of a Room that several instances of its `zone` give at one instant, at 08:00, each in a dataset of its own
//! or in one (clause 4.5.5).

use std::fmt;

/// One instance of the `zone` of a Room at 08:00.
#[derive(Debug, Clone)]
pub struct ZoneAtEight {
    /// The zone.
    zone: &'static str,
    /// The `datasetId` of the instance, none for the default one.
    dataset: Option<String>,
}

impl ZoneAtEight {
    /// The default instance giving `zone`.
    #[must_use]
    pub const fn of_the_default(zone: &'static str) -> ZoneAtEight {
        ZoneAtEight { zone, dataset: None }
    }

    /// The instance of `dataset` giving `zone`.
    #[must_use]
    pub const fn within(dataset: String, zone: &'static str) -> ZoneAtEight {
        ZoneAtEight { zone, dataset: Some(dataset) }
    }
}

impl fmt::Display for ZoneAtEight {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            r#"{{"type": "Property", "value": "{}", "observedAt": "2026-11-06T08:00:00Z""#,
            self.zone
        )?;
        if let Some(dataset) = &self.dataset {
            write!(formatter, r#", "datasetId": "{dataset}""#)?;
        }
        formatter.write_str("}")
    }
}

/// The member `zone` of a Room holding `instances` in their order.
#[must_use]
pub fn zones(instances: &[ZoneAtEight]) -> String {
    let instances: Vec<String> = instances.iter().map(ToString::to_string).collect();
    format!(r#""zone": [{}]"#, instances.join(", "))
}

#[cfg(test)]
mod tests {
    use crate::coinciding_zones::{ZoneAtEight, zones};
    use googletest::prelude::*;
    use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};

    #[gtest]
    fn each_instance_is_written_in_its_dataset() -> Result<()> {
        let member = zones(&[
            ZoneAtEight::within("urn:ngsi-ld:Dataset:a".to_owned(), "north"),
            ZoneAtEight::of_the_default("south"),
        ]);
        let room: Value = sonic_rs::from_str(&format!("{{{member}}}"))?;
        let written: Vec<(Option<&str>, Option<&str>)> = room
            .get("zone")
            .and_then(Value::as_array)
            .or_fail()?
            .iter()
            .map(|instance| (instance.get("value").and_then(Value::as_str), instance.get("datasetId").and_then(Value::as_str)))
            .collect();
        verify_that!(written, eq(&vec![(Some("north"), Some("urn:ngsi-ld:Dataset:a")), (Some("south"), None)]))
    }
}
