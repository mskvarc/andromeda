//! Pins the bytes the stored-document codec writes for one rich entity.

use crate::{
    document::{EntityDocument, instance_document::InstanceDocument},
    entity_state::EntityState,
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use pretty_assertions::assert_eq;

/// The expanded entity as a client writes it: `N:` stands for the NGSI-LD vocabulary namespace and `TIMES` for the system times of an instance.
const RICH_DOCUMENT: &str = r#"[{"@id":"urn:ngsi-ld:Building:rich","@type":["https://ex.org/Building"],
"https://ex.org/speed":[{"@type":["N:Property"],"N:hasValue":[{"@value":12.50}],"N:unitCode":[{"@value":"KMH"}],"N:observedAt":[{"@type":"N:DateTime","@value":"2025-01-01T00:00:01Z"}],TIMES,"https://ex.org/accuracy":[{"@type":["N:Property"],"N:hasValue":[{"@value":1E-7}],TIMES}]}],
"https://ex.org/huge":[{"@type":["N:Property"],"N:hasValue":[{"@value":18446744073709551616}],TIMES}],
"https://ex.org/street":[{"@type":["N:LanguageProperty"],"N:hasLanguageMap":[{"@value":"Grand Place","@language":"fr"},{"@value":"Grote Markt","@language":"nl"},{"@value":"Market"}],TIMES}],
"https://ex.org/config":[{"@type":["N:JsonProperty"],"N:hasJSON":[{"@type":"@json","@value":{"z":[1,2.0,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}}],TIMES}],
"N:location":[{"@type":["N:GeoProperty"],"N:hasValue":[{"@type":["https://purl.org/geojson/vocab#Polygon"],"https://purl.org/geojson/vocab#coordinates":[{"@list":[{"@list":[{"@list":[{"@value":0.0},{"@value":0.0}]},{"@list":[{"@value":2.5},{"@value":0.0}]},{"@list":[{"@value":2.5},{"@value":2.5}]},{"@list":[{"@value":0.0},{"@value":0.0}]}]}]}]}],TIMES}],
"https://ex.org/owner":[{"@type":["N:Relationship"],"N:hasObject":[{"@id":"urn:ngsi-ld:Person:1"}],"N:datasetId":[{"@id":"urn:ngsi-ld:Dataset:o"}],TIMES}]}]"#;

/// The stored document of [`RICH_DOCUMENT`] with the system times: `~T` stands for the comma and system times of an instance.
const STORED_STATE: &str = r#"[{"@id":"urn:ngsi-ld:Building:rich","@type":["https://ex.org/Building"],"https://ex.org/speed":[{"@type":["N:Property"],"N:hasValue":[{"@value":12.5}],"N:unitCode":[{"@value":"KMH"}],"N:observedAt":[{"@type":"N:DateTime","@value":"2025-01-01T00:00:01Z"}]~T,"https://ex.org/accuracy":[{"@type":["N:Property"],"N:hasValue":[{"@value":1e-7}]~T}]}],"https://ex.org/huge":[{"@type":["N:Property"],"N:hasValue":[{"@value":18446744073709551616}]~T}],"https://ex.org/street":[{"@type":["N:LanguageProperty"],"N:hasLanguageMap":[{"@value":"Grand Place","@language":"fr"},{"@value":"Grote Markt","@language":"nl"},{"@value":"Market"}]~T}],"https://ex.org/config":[{"@type":["N:JsonProperty"],"N:hasJSON":[{"@type":"@json","@value":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}}]~T}],"N:location":[{"@type":["N:GeoProperty"],"N:hasValue":[{"@type":["https://purl.org/geojson/vocab#Polygon"],"https://purl.org/geojson/vocab#coordinates":[{"@list":[{"@list":[{"@list":[{"@value":0},{"@value":0}]},{"@list":[{"@value":2.5},{"@value":0}]},{"@list":[{"@value":2.5},{"@value":2.5}]},{"@list":[{"@value":0},{"@value":0}]}]}]}]}]~T}],"https://ex.org/owner":[{"@type":["N:Relationship"],"N:hasObject":[{"@id":"urn:ngsi-ld:Person:1"}]~T,"N:datasetId":[{"@id":"urn:ngsi-ld:Dataset:o"}]}]}]"#;

/// The written document of [`RICH_DOCUMENT`], which orders the members of an instance as its decoded form does.
const WRITTEN_DOCUMENT: &str = r#"[{"@id":"urn:ngsi-ld:Building:rich","@type":["https://ex.org/Building"],"https://ex.org/speed":[{"@type":["N:Property"],"N:hasValue":[{"@value":12.5}],"N:observedAt":[{"@type":"N:DateTime","@value":"2025-01-01T00:00:01Z"}]~T,"N:unitCode":[{"@value":"KMH"}],"https://ex.org/accuracy":[{"@type":["N:Property"],"N:hasValue":[{"@value":1e-7}]~T}]}],"https://ex.org/huge":[{"@type":["N:Property"],"N:hasValue":[{"@value":18446744073709551616}]~T}],"https://ex.org/street":[{"@type":["N:LanguageProperty"],"N:hasLanguageMap":[{"@value":"Grand Place","@language":"fr"},{"@value":"Grote Markt","@language":"nl"},{"@value":"Market"}]~T}],"https://ex.org/config":[{"@type":["N:JsonProperty"],"N:hasJSON":[{"@type":"@json","@value":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}}]~T}],"N:location":[{"@type":["N:GeoProperty"],"N:hasValue":[{"@type":["https://purl.org/geojson/vocab#Polygon"],"https://purl.org/geojson/vocab#coordinates":[{"@list":[{"@list":[{"@list":[{"@value":0},{"@value":0}]},{"@list":[{"@value":2.5},{"@value":0}]},{"@list":[{"@value":2.5},{"@value":2.5}]},{"@list":[{"@value":0},{"@value":0}]}]}]}]}]~T}],"https://ex.org/owner":[{"@type":["N:Relationship"],"N:hasObject":[{"@id":"urn:ngsi-ld:Person:1"}]~T,"N:datasetId":[{"@id":"urn:ngsi-ld:Dataset:o"}]}]}]"#;

const TIMES: &str =
    r#""N:createdAt":[{"@type":"N:DateTime","@value":"2026-10-01T17:39:35.497983Z"}],"N:modifiedAt":[{"@type":"N:DateTime","@value":"2026-10-01T17:40:00Z"}]"#;

fn namespaced(template: &str) -> String {
    template.replace("N:", "https://uri.etsi.org/ngsi-ld/")
}

fn rich_document() -> String {
    namespaced(&RICH_DOCUMENT.replace("TIMES", TIMES))
}

fn with_times(template: &str) -> String {
    namespaced(&template.replace("~T", &format!(",{TIMES}")))
}

fn without_times(template: &str) -> String {
    namespaced(&template.replace("~T", ""))
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("a JSON document")
}

#[test]
fn golden_stored_state_of_the_rich_entity() {
    let state = EntityState::from_slice(rich_document().as_bytes()).expect("a stored entity");
    assert_eq!(
        [
            text(state.to_vec().expect("the state encodes")),
            text(state.to_vec_with(SysAttrsInclusion::Strip).expect("the state encodes")),
        ],
        [with_times(STORED_STATE), without_times(STORED_STATE)]
    );
}

#[test]
fn golden_written_document_of_the_rich_entity() {
    let document = EntityDocument::from_slice(rich_document().as_bytes()).expect("a written document");
    assert_eq!(text(document.to_vec().expect("the document encodes")), with_times(WRITTEN_DOCUMENT));
}

#[test]
fn golden_written_instance_fragment() {
    let fragment = namespaced(
        r#"{"@type":["N:Property"],"N:hasValue":[{"@value":12.50}],"N:unitCode":[{"@value":"KMH"}],"https://ex.org/accuracy":[{"@type":["N:Property"],"N:hasValue":[{"@value":1E-7}]}]}"#,
    );
    let attribute = "https://ex.org/speed".parse::<AttributeName>().expect("an attribute name");
    let instance = InstanceDocument::from_slice(&attribute, fragment.as_bytes()).expect("a written fragment");
    assert_eq!(
        text(instance.to_vec().expect("the fragment encodes")),
        namespaced(
            r#"[{"@type":["N:Property"],"N:hasValue":[{"@value":12.5}],"N:unitCode":[{"@value":"KMH"}],"https://ex.org/accuracy":[{"@type":["N:Property"],"N:hasValue":[{"@value":1e-7}]}]}]"#
        )
    );
}
