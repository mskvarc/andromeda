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
use andromeda_ngsi_ld_geometry::{geojson::GeometryError, geometry_type::GeometryType, typed_geometry_refusal::TypedGeometryRefusal};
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

/// The type of `text` read as a geometry through `reading`, or the refusal of
/// the geometry; a geometry carrying a keyword member reads as none.
fn geometry_type(text: &RawValue, reading: ContextReading<'_>) -> Result<Option<GeometryType>, GeometryError> {
    match reading.read(JsonPiece::new(text)).read_geometry().expect("read to its end").into_typed() {
        Ok(geometry) => Ok(Some(geometry.form().geometry_type())),
        Err(TypedGeometryRefusal::JsonLdKeyword { .. }) => Ok(None),
        Err(TypedGeometryRefusal::Geometry(refusal)) => Err(refusal),
    }
}

/// Clause 4.4: `@type` in a geometry of a document is its `type`, under the
/// keyword spellings alone and under a context aliasing `@type`.
#[test]
fn a_geometry_reads_the_keyword_spelling_of_type_as_its_type() {
    let aliases = aliasing("tps", "type");
    let none = ContainerTerms::none();
    let text = written(r#"{"@type": "Point", "coordinates": [1, 2]}"#);
    for reading in [ContextReading::keyword_spellings(), ContextReading::new(&aliases, &none)] {
        pretty_assertions::assert_eq!(geometry_type(&text, reading).ok(), Some(Some(GeometryType::Point)));
    }
}

/// Clause 4.4 and JSON-LD 1.1 section 4.1.6: `type`, `@type` and an alias of
/// `@type` are one key; an alias the context does not define is no type.
#[test]
fn a_geometry_reads_its_type_alike_in_its_three_spellings() {
    let aliases = aliasing("tps", "type");
    let none = ContainerTerms::none();
    let spellings = ["type", "@type", "tps"].map(|name| written(&format!(r#"{{"{name}": "Point", "coordinates": [1, 2]}}"#)));
    for text in &spellings {
        pretty_assertions::assert_eq!(
            geometry_type(text, ContextReading::new(&aliases, &none)).ok(),
            Some(Some(GeometryType::Point)),
            "{text}"
        );
    }
    let [plain, keyword, alias] = &spellings;
    for text in [plain, keyword] {
        pretty_assertions::assert_eq!(
            geometry_type(text, ContextReading::keyword_spellings()).ok(),
            Some(Some(GeometryType::Point)),
            "{text}"
        );
    }
    assert!(matches!(
        geometry_type(alias, ContextReading::keyword_spellings()),
        Err(GeometryError::MissingType)
    ));
}

/// Clause 4.4 with IETF RFC 7946 section 6.1: `@id`, and a term a context
/// aliases to `@id`, are the geometry's foreign member `id`.
#[test]
fn a_geometry_reads_the_keyword_spelling_of_id_and_its_alias_as_its_member_id() {
    let aliases = aliasing("ident", "id");
    let none = ContainerTerms::none();
    let aliasing_reading = ContextReading::new(&aliases, &none);
    for (name, reading) in [
        ("@id", ContextReading::keyword_spellings()),
        ("@id", aliasing_reading),
        ("ident", aliasing_reading),
        ("id", aliasing_reading),
    ] {
        let text = written(&format!(r#"{{"type": "Point", "coordinates": [1, 2], "{name}": "urn:ngsi-ld:Geometry:1"}}"#));
        let geometry = reading
            .read(JsonPiece::new(&text))
            .read_geometry()
            .expect("read to its end")
            .into_typed()
            .expect("a point, with no keyword member");
        let foreign: Vec<(String, &str)> = geometry
            .members()
            .map_or_default(|members| members.foreign().iter().map(|(member, value)| (member.to_string(), value.text())).collect());
        pretty_assertions::assert_eq!(foreign, vec![("id".to_owned(), r#""urn:ngsi-ld:Geometry:1""#)], "{name}");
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
/// may define a term of its own for; the keyword spelling `@id` reaches the
/// entry's decoding as written.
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

/// The typed-member reading of a body's reading applies a term only where the
/// body's context defines one for a core term: under the keyword spellings
/// alone, or beside containers of terms for no core term, a typed member of
/// the body is decoded as written.
#[test]
fn the_typed_member_reading_of_a_body_applies_only_the_terms_its_context_defines_for_core_terms() {
    assert!(ContextReading::keyword_spellings().for_typed_member().reads_as_written());
    let mut tags = ContainerTerms::none();
    tags.contain("tags", TermContainer::Set);
    assert!(
        ContextReading::new(CoreTermAliases::keyword_spellings(), &tags)
            .for_typed_member()
            .reads_as_written()
    );
    let aliases = aliasing("ident", "id");
    let none = ContainerTerms::none();
    assert!(!ContextReading::new(&aliases, &none).for_typed_member().reads_as_written());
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
