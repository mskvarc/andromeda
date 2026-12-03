use crate::{
    compact_node::{
        CompactNode,
        bounded_piece::BoundedPiece,
        context_reading::ContextReading,
        tests::{limit, values},
    },
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::{geometry_members::JsonLdKeywords, geometry_type::GeometryType};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::marker::PhantomData;

/// The text `text` as raw JSON, written as it stands.
fn written(text: &str) -> Box<RawValue> {
    RawValue::from_string(text.to_owned()).expect("the fixture is JSON")
}

/// The keyword spellings with `alias` read as `core`.
fn aliasing(alias: &str, core: &'static str) -> CoreTermAliases {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias(alias, core);
    aliases
}

/// An object whose one member names a target, as an `objectList` entry does.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// The target.
    object: String,
}

/// JSON-LD 1.1 API section 6.2.2: compaction writes the `type` of a geometry
/// node under the context's alias of `@type`, and the geometry reads through
/// it.
#[test]
fn a_geometry_reads_its_type_through_an_alias_of_type() {
    let aliases = aliasing("tps", "type");
    let none = ContainerTerms::none();
    let text = written(r#"{"tps": "Point", "coordinates": [1, 2]}"#);
    let geometry = ContextReading::new(&aliases, &none).read(JsonPiece::new(&text)).read_geometry().expect("read");
    pretty_assertions::assert_eq!(
        geometry.into_geometry().map(|geometry| geometry.form().geometry_type()).ok(),
        Some(GeometryType::Point)
    );
}

/// JSON-LD 1.1 section 4.6: under a `@set` alias of `@type` the type is
/// written as an array of one, read as its one element.
#[test]
fn a_geometry_reads_its_type_without_the_container_of_its_alias() {
    let aliases = aliasing("tps", "type");
    let mut containers = ContainerTerms::none();
    containers.contain("tps", TermContainer::Set);
    let text = written(r#"{"tps": ["Point"], "coordinates": [1, 2]}"#);
    let geometry = ContextReading::new(&aliases, &containers)
        .read(JsonPiece::new(&text))
        .read_geometry()
        .expect("read");
    pretty_assertions::assert_eq!(
        geometry.into_geometry().map(|geometry| geometry.form().geometry_type()).ok(),
        Some(GeometryType::Point)
    );
}

/// A JSON-LD keyword is no `GeoJSON` member: `@type` in a geometry stays the
/// keyword it is under every context.
#[test]
fn a_geometry_keeps_the_keyword_spelling_of_type_as_written() {
    let aliases = aliasing("tps", "type");
    let none = ContainerTerms::none();
    let text = written(r#"{"@type": "Point", "coordinates": [1, 2]}"#);
    for reading in [ContextReading::keyword_spellings(), ContextReading::new(&aliases, &none)] {
        let geometry = reading.read(JsonPiece::new(&text)).read_geometry().expect("read");
        pretty_assertions::assert_eq!(geometry.json_ld_keywords(), JsonLdKeywords::Present);
    }
}

/// A geometry read through an alias is read against the position limit of the
/// document it belongs to.
#[test]
fn a_geometry_read_through_an_alias_keeps_its_position_limit() {
    let aliases = aliasing("tps", "type");
    let none = ContainerTerms::none();
    let budget = values();
    let text = written(r#"{"tps": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]}"#);
    let bounded = BoundedPiece::new(JsonPiece::new(&text), limit(1), &budget);
    let geometry = ContextReading::new(&aliases, &none).read(bounded).read_geometry().expect("read to its end");
    pretty_assertions::assert_eq!(geometry.exceeded_positions(), Some(limit(1)));
}

/// Clause 4.5.22.2: an entry names its target under `object`, which a context
/// may define a term of its own for; the keyword spelling `@id` stays as
/// written.
#[test]
fn a_typed_member_reads_its_member_names_through_the_terms_of_its_context() {
    let aliases = aliasing("o", "object");
    let none = ContainerTerms::none();
    let reading = ContextReading::new(&aliases, &none);
    let under_term = written(r#"{"o": "urn:ngsi-ld:T:1"}"#);
    let keyword = written(r#"{"@id": "urn:ngsi-ld:T:1"}"#);
    pretty_assertions::assert_eq!(
        reading.read(JsonPiece::new(&under_term)).decoded_through_terms(PhantomData::<Entry>).ok(),
        Some(Entry {
            object: "urn:ngsi-ld:T:1".to_owned()
        })
    );
    assert!(JsonPiece::new(&under_term).decoded_through_terms(PhantomData::<Entry>).is_err());
    assert!(reading.read(JsonPiece::new(&keyword)).decoded_through_terms(PhantomData::<Entry>).is_err());
}

/// A reading that reads every name as written leaves the decoding to the
/// seed alone; the keyword spellings count only when the reading reads them.
#[test]
fn a_reading_reads_as_written_only_when_it_applies_no_term() {
    let aliases = aliasing("tps", "type");
    let mut containers = ContainerTerms::none();
    containers.contain("tps", TermContainer::Set);
    let typed = ContextReading::of_typed_member();
    assert!(typed.reads_as_written());
    assert!(typed.with_aliases(CoreTermAliases::keyword_spellings()).reads_as_written());
    assert!(!typed.with_aliases(&aliases).reads_as_written());
    assert!(!typed.with_aliases(&aliases).with_containers(&containers).reads_as_written());
    assert!(typed.with_containers(&containers).reads_as_written());
    assert!(!ContextReading::keyword_spellings().reads_as_written());
}

/// IETF RFC 7946 section 6.1: a foreign member of a geometry is data. The
/// container of a term that stands for no core term is left as written inside
/// a typed member, while that of an alias of `@type` is undone.
#[test]
fn a_typed_member_undoes_only_the_containers_of_terms_for_core_terms() {
    let aliases = aliasing("tps", "type");
    let mut containers = ContainerTerms::none();
    containers.contain("tps", TermContainer::Set);
    containers.contain("tags", TermContainer::Set);
    let typed = ContextReading::of_typed_member().with_aliases(&aliases).with_containers(&containers);
    pretty_assertions::assert_eq!(typed.container_of("tps"), Some(TermContainer::Set));
    pretty_assertions::assert_eq!(typed.container_of("tags"), None);
    pretty_assertions::assert_eq!(ContextReading::new(&aliases, &containers).container_of("tags"), Some(TermContainer::Set));
    let mut attribute_only = ContainerTerms::none();
    attribute_only.contain("tags", TermContainer::Set);
    assert!(
        ContextReading::of_typed_member()
            .with_aliases(&aliases)
            .with_containers(&attribute_only)
            .undone_containers()
            .is_none()
    );
}
