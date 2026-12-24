//! The names a write may give the attributes of an entity.
//!
//! Clause 4.5.1: "Terms defined in the Core Context as non-reified Properties
//! (such as "datasetId", "instanceId", etc.) shall not be used as Attribute
//! names". A document that names an attribute by a member of the expanded form
//! is no document any reading makes, so what is left to the write is `lang`: a
//! holder may have an attribute of that name and is read with it.

use crate::{
    document::{EntityDocument, attribute_member::AttributeMember},
    member_role::MemberRole,
    refusal::EntityRefusal,
};

impl EntityDocument {
    /// Hold the names of the attributes a write gives an entity to clause 4.5.1.
    ///
    /// # Errors
    ///
    /// Returns [`EntityRefusal::ReservedAttributeName`] for the first attribute
    /// named by a term the core `@context` defines for itself.
    pub fn admit_attribute_names(&self) -> Result<(), EntityRefusal> {
        let named = |member: &AttributeMember| match member {
            AttributeMember::Instances(_) => true,
            // The deletion of a member names the one a holder has.
            AttributeMember::Remove => false,
        };
        let reserved = self
            .attributes()
            .iter()
            .find(|(name, member)| named(member) && MemberRole::of(name.as_str()) == MemberRole::Lang);
        match reserved {
            Some((name, _)) => Err(EntityRefusal::ReservedAttributeName {
                attribute: name.clone(), // clone: the refusal outlives the borrowed document
            }),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{document::EntityDocument, refusal::EntityRefusal};
    use sonic_rs::json;

    const LANG: &str = "https://uri.etsi.org/ngsi-ld/lang";

    /// The document of an entity whose attribute `name` is `member`.
    fn document(name: &str, member: &sonic_rs::Value) -> EntityDocument {
        let written = json!([{"@id": "urn:ngsi-ld:Sign:1", "@type": ["https://example.org/Sign"], name: member}]);
        EntityDocument::from_slice(&sonic_rs::to_vec(&written).expect("JSON")).expect("a written document decodes")
    }

    /// Clause 4.5.1 with the core `@context`, which defines `lang`: a write
    /// gives no entity an attribute of that name, and may delete the one an
    /// entity has.
    #[test]
    fn no_write_names_an_attribute_lang() {
        let property = json!([{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "nl"}]}]);
        assert!(matches!(
            document(LANG, &property).admit_attribute_names(),
            Err(EntityRefusal::ReservedAttributeName { attribute }) if attribute.as_str() == LANG
        ));
        assert!(document("https://example.org/lang", &property).admit_attribute_names().is_ok());
        let deletion = json!([{"@value": "urn:ngsi-ld:null"}]);
        assert!(document(LANG, &deletion).admit_attribute_names().is_ok());
    }
}
