//! What a rendering can fail at.
//!
//! Almost nothing. A rendering reads values that are already valid (the
//! resource was parsed on the way in and the representation options are typed),
//! so the failures a rendering can reach are the serialiser refusing to build
//! a value, the body's sink refusing its bytes, a page passing its byte
//! ceiling, and a Temporal Evolution asked for in the one media type it has
//! no form in.

use crate::page_ceiling::PageTooLarge;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use std::io::Error as IoError;
use strum::Display;
use thiserror::Error;

/// The rendering a serialisation failed under.
///
/// Carried so the message says which of the renderings could not be built;
/// none of them is recoverable, and the distinction exists for the operator
/// reading the log, not for the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
pub enum RenderedShape {
    /// A clause 4.5.1 entity rendering.
    #[strum(serialize = "entity")]
    Entity,
    /// A clause 4.5.16 `GeoJSON` Feature.
    #[strum(serialize = "GeoJSON Feature")]
    GeoJsonFeature,
    /// A clause 4.5.16 `GeoJSON` `FeatureCollection`.
    #[strum(serialize = "GeoJSON FeatureCollection")]
    GeoJsonFeatureCollection,
    /// A clause 4.5.6 Temporal Evolution of an Entity.
    #[strum(serialize = "temporal entity")]
    TemporalEntity,
    /// A resource that is no entity: a Subscription, a Registration, a
    /// Snapshot, an `EntityMap`, a batch operation result or type information.
    #[strum(serialize = "resource")]
    Resource,
}

/// A rendering that could not be built.
#[derive(Debug, Error)]
pub enum RenderError {
    /// The serialiser refused to build the value for a rendering.
    #[error("the {shape} rendering could not be serialised: {}", JsonErrorText::new(.source))]
    Serialization {
        /// Which rendering was being built.
        shape: RenderedShape,
        /// What the serialiser reported.
        source: sonic_rs::Error,
    },
    /// The sink the body is written into refused the bytes of a rendering.
    #[error("the {shape} rendering could not be written to the body: {source}")]
    Write {
        /// Which rendering was being written.
        shape: RenderedShape,
        /// What the sink reported.
        source: IoError,
    },
    /// A Temporal Evolution was asked for as `GeoJSON`, which clause 4.5.16
    /// defines for Entities only.
    #[error("a Temporal Evolution has no GeoJSON representation")]
    TemporalGeoJson,
    /// A page of a collection passed the bytes one page may hold, and was
    /// refused at the member that passed it (clause 5.5.6 `TooManyResults`).
    #[error(transparent)]
    PageTooLarge(#[from] PageTooLarge),
}

impl RenderError {
    /// A serialisation failure under the given rendering.
    #[must_use]
    pub const fn serialization(shape: RenderedShape, source: sonic_rs::Error) -> RenderError {
        RenderError::Serialization { shape, source }
    }

    /// A failure of the body's sink under the given rendering.
    #[must_use]
    pub const fn write(shape: RenderedShape, source: IoError) -> RenderError {
        RenderError::Write { shape, source }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::{RenderError, RenderedShape};

    /// A `sonic_rs::Error`, obtained the only way one can be: by asking the
    /// reader to do something it refuses.
    fn a_serde_error() -> sonic_rs::Error {
        sonic_rs::from_str::<u8>("not a number").expect_err("the input is not a u8")
    }

    #[test]
    fn the_message_names_the_rendering_that_failed() {
        let error = RenderError::serialization(RenderedShape::GeoJsonFeatureCollection, a_serde_error());
        assert!(
            error
                .to_string()
                .starts_with("the GeoJSON FeatureCollection rendering could not be serialised:"),
            "unexpected message: {error}"
        );
    }

    #[test]
    fn every_shape_renders_a_distinct_name() {
        let shapes = [
            RenderedShape::Entity,
            RenderedShape::GeoJsonFeature,
            RenderedShape::GeoJsonFeatureCollection,
            RenderedShape::TemporalEntity,
            RenderedShape::Resource,
        ];
        let names: Vec<String> = shapes.iter().map(ToString::to_string).collect();
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        pretty_assertions::assert_eq!(unique.len(), names.len(), "two shapes render the same name: {names:?}");
    }
}
