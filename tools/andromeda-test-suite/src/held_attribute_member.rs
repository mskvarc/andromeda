//! Text of entities and entity fragments whose one attribute holds, under a term of the body `@context` that redefines
//! the core term of one of its members other than the value member, millions of numbers in a `@list`. The request
//! reader holds such a member as written for the JSON-LD processor, which counts it against the entity value budget
//! as it counts a value expanded under that term: the list object and each number.

use crate::many_entries::{entity_text, member_text, numbers, with_context};
use strum::EnumIter;

/// The member of an attribute held under a term with a `@list` container.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum HeldAttributeMember {
    /// The `unitCode` of a Property.
    UnitCode,
    /// The `valueType` of a Property.
    ValueType,
    /// The `objectType` of a Relationship.
    ObjectType,
    /// The `datasetId` of a Property.
    DatasetId,
    /// The `observedAt` of a Property.
    ObservedAt,
    /// The `json` of a `JsonProperty`, under a term without the `@json` type mapping.
    Json,
}

impl HeldAttributeMember {
    /// The term the member is written under and the IRI of its core term.
    const fn term(self) -> (&'static str, &'static str) {
        match self {
            HeldAttributeMember::UnitCode => ("heldUnitCode", "https://uri.etsi.org/ngsi-ld/unitCode"),
            HeldAttributeMember::ValueType => ("heldValueType", "https://uri.etsi.org/ngsi-ld/hasValueType"),
            HeldAttributeMember::ObjectType => ("heldObjectType", "https://uri.etsi.org/ngsi-ld/hasObjectType"),
            HeldAttributeMember::DatasetId => ("heldDatasetId", "https://uri.etsi.org/ngsi-ld/datasetId"),
            HeldAttributeMember::ObservedAt => ("heldObservedAt", "https://uri.etsi.org/ngsi-ld/observedAt"),
            HeldAttributeMember::Json => ("heldJson", "https://uri.etsi.org/ngsi-ld/hasJSON"),
        }
    }

    /// The body `@context` defining the term the member is written under with a `@list` container.
    fn context(self) -> String {
        let (term, iri) = self.term();
        format!(r#"[{{"{term}":{{"@id":"{iri}","@container":"@list"}}}}]"#)
    }

    /// The numbers the member holds when the attribute counts `values` values of the entity value budget: the list
    /// object, and the one value of a Property or the one target of a Relationship beside it.
    #[must_use]
    pub const fn numbers_for(self, values: u64) -> u64 {
        match self {
            HeldAttributeMember::UnitCode
            | HeldAttributeMember::ValueType
            | HeldAttributeMember::ObjectType
            | HeldAttributeMember::DatasetId
            | HeldAttributeMember::ObservedAt => values.saturating_sub(2),
            HeldAttributeMember::Json => values.saturating_sub(1),
        }
    }

    /// The text of an object holding, as `member`, the attribute whose held member holds the numbers `0..count`.
    fn member(self, member: &str, count: usize) -> String {
        let (term, _iri) = self.term();
        let held = format!(r#""{term}":{}"#, numbers(count));
        let attribute = match self {
            HeldAttributeMember::UnitCode | HeldAttributeMember::ValueType | HeldAttributeMember::DatasetId | HeldAttributeMember::ObservedAt => {
                format!(r#"{{"type":"Property","value":1,{held}}}"#)
            }
            HeldAttributeMember::ObjectType => format!(r#"{{"type":"Relationship","object":"urn:ngsi-ld:Target:1",{held}}}"#),
            HeldAttributeMember::Json => format!(r#"{{"type":"JsonProperty",{held}}}"#),
        };
        member_text(member, &attribute)
    }

    /// The text of an entity of `id` and `entity_type` whose attribute `member` holds the member, holding `count`
    /// numbers, under the body `@context` defining its term.
    #[must_use]
    pub fn entity(self, id: &str, entity_type: &str, member: &str, count: usize) -> String {
        with_context(&self.context(), &entity_text(id, entity_type, &self.member(member, count)))
    }

    /// The text of an entity fragment (the body of a merge) whose attribute `member` holds the member, holding `count`
    /// numbers, under the body `@context` defining its term.
    #[must_use]
    pub fn fragment(self, member: &str, count: usize) -> String {
        with_context(&self.context(), &self.member(member, count))
    }
}

#[cfg(test)]
mod tests {
    use crate::held_attribute_member::HeldAttributeMember;
    use googletest::prelude::*;
    use sonic_rs::{Array, JsonContainerTrait, JsonValueTrait, Object, Value};
    use strum::IntoEnumIterator;

    #[gtest]
    fn every_member_is_written_under_its_list_term_holding_the_numbers() -> Result<()> {
        for member in HeldAttributeMember::iter() {
            let entity: Value = sonic_rs::from_str(&member.entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3))?;
            let (term, iri) = member.term();
            let held = entity.get("m").and_then(|attribute| attribute.get(term));
            expect_that!(held.and_then(Value::as_array).map(Array::len), some(eq(3)), "{member:?}");
            let defined = entity.get("@context").and_then(|context| context.get(0)).and_then(|context| context.get(term));
            expect_that!(defined.and_then(|term| term.get("@id")).and_then(Value::as_str), some(eq(iri)), "{member:?}");
            expect_that!(
                defined.and_then(|term| term.get("@container")).and_then(Value::as_str),
                some(eq("@list")),
                "{member:?}"
            );
            let fragment: Value = sonic_rs::from_str(&member.fragment("m", 3))?;
            expect_that!(fragment.as_object().map(Object::len), some(eq(2)), "{member:?}");
        }
        Ok(())
    }
}
