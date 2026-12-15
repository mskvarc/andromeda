//! Entity bodies whose structure grows past the entity value budget: many concise attributes, many instances of one
//! attribute, or many sub-attributes of one instance.

use std::fmt::{self, Write};
use strum::EnumIter;

/// The structure of an entity that grows with the children written into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter)]
pub enum GrowingStructure {
    /// Concise attributes `a0`, `a1`, and so on, each one number.
    ConciseAttributes,
    /// Instances of the one attribute `a`, each a Property holding one number.
    Instances,
    /// Sub-attributes `s0`, `s1`, and so on of the one Property `a`, each one number.
    SubAttributes,
}

impl GrowingStructure {
    /// The JSON values the entity counts for `children` children: the entity, its `id` and `type`, the children,
    /// and what holds them.
    #[must_use]
    pub const fn values(self, children: u64) -> u64 {
        match self {
            GrowingStructure::ConciseAttributes => 3 + children,
            GrowingStructure::Instances => 4 + 3 * children,
            GrowingStructure::SubAttributes => 6 + children,
        }
    }

    /// The text of an entity of `id` and `entity_type` holding `children` children.
    ///
    /// # Errors
    ///
    /// Returns the formatting error of a write into the text, which a `String` never gives.
    pub fn entity(self, id: &str, entity_type: &str, children: usize) -> Result<String, fmt::Error> {
        let mut text = format!(r#"{{"id":"{id}","type":"{entity_type}","#);
        match self {
            GrowingStructure::ConciseAttributes => numbered(&mut text, "a", children)?,
            GrowingStructure::Instances => {
                text.push_str(r#""a":["#);
                for index in 0..children {
                    let separator = if index == 0 { "" } else { "," };
                    write!(text, r#"{separator}{{"type":"Property","value":{index}}}"#)?;
                }
                text.push(']');
            }
            GrowingStructure::SubAttributes => {
                text.push_str(r#""a":{"type":"Property","value":0,"#);
                numbered(&mut text, "s", children)?;
                text.push('}');
            }
        }
        text.push('}');
        Ok(text)
    }
}

/// Write `count` members `{prefix}0` to `{prefix}{count - 1}`, each holding its index, separated by commas.
fn numbered(text: &mut String, prefix: &str, count: usize) -> fmt::Result {
    (0..count).try_for_each(|index| {
        let separator = if index == 0 { "" } else { "," };
        write!(text, r#"{separator}"{prefix}{index}":{index}"#)
    })
}

#[cfg(test)]
mod tests {
    use crate::growing_structure::GrowingStructure;
    use googletest::prelude::*;
    use sonic_rs::{Array, JsonContainerTrait, JsonValueTrait, Value};
    use strum::IntoEnumIterator;

    #[gtest]
    fn every_structure_writes_an_entity_counting_the_values_it_declares() -> Result<()> {
        for structure in GrowingStructure::iter() {
            let entity: Value = sonic_rs::from_str(&structure.entity("urn:ngsi-ld:Probe:1", "Probe", 3)?)?;
            expect_that!(entity.get("id").and_then(Value::as_str), some(eq("urn:ngsi-ld:Probe:1")), "{structure:?}");
            let counted = count(&entity);
            expect_that!(counted, eq(structure.values(3)), "{structure:?}");
        }
        Ok(())
    }

    #[gtest]
    fn instances_are_properties_of_one_attribute_and_sub_attributes_members_of_its_instance() -> Result<()> {
        let instances: Value = sonic_rs::from_str(&GrowingStructure::Instances.entity("urn:ngsi-ld:Probe:1", "Probe", 2)?)?;
        expect_that!(instances.get("a").and_then(Value::as_array).map(Array::len), some(eq(2)));
        let nested: Value = sonic_rs::from_str(&GrowingStructure::SubAttributes.entity("urn:ngsi-ld:Probe:1", "Probe", 2)?)?;
        expect_that!(nested.get("a").and_then(|instance| instance.get("s1")).and_then(Value::as_u64), some(eq(1)));
        Ok(())
    }

    /// Every scalar, array and object `value` holds, itself included, member names not counted.
    fn count(value: &Value) -> u64 {
        1 + value.as_array().map_or(0, |array| array.iter().map(count).sum())
            + value.as_object().map_or(0, |object| object.iter().map(|(_, member)| count(member)).sum())
    }
}
