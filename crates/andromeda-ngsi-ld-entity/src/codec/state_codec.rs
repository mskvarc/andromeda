//! The canonical codec of [`EntityState`]: the stored document,
//! `[{"@id": .., "@type": [..], <members>}]`, to and from bytes.
//!
//! Decoding reads the written document and converts it with the same rules a
//! create applies, so a document the store could never hold (one carrying the
//! NGSI-LD Null, a repeated `datasetId`, a `GeometryCollection`) is refused
//! with a typed [`EntityRefusal`] naming the attribute and the dataset.

use crate::{
    codec::{decode_context::DecodeContext, entity_decode::DocumentSeed, entity_encode::StateNodeOut},
    document::EntityDocument,
    entity_state::EntityState,
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{DeserializeSeed, Error},
};
use std::iter::once;

impl Serialize for EntityState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        StateOut {
            state: self,
            system_times: SysAttrsInclusion::Include,
        }
        .serialize(serializer)
    }
}

/// The stored document of one state, the clause 4.8 times of its attribute
/// instances written as `system_times` says.
struct StateOut<'a> {
    /// The entity.
    state: &'a EntityState,
    /// Whether the attribute instances' times are written.
    system_times: SysAttrsInclusion,
}

impl Serialize for StateOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(once(StateNodeOut {
            state: self.state,
            system_times: self.system_times,
        }))
    }
}

impl<'de> Deserialize<'de> for EntityState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<EntityState, D::Error> {
        let context = DecodeContext::default();
        let document = DocumentSeed { context: &context }.deserialize(deserializer)?;
        EntityState::try_from(document).map_err(D::Error::custom)
    }
}

/// The bytes a stored document is first written into: one page, which a
/// typical stored entity fits, so the buffer is not grown and copied again
/// and again as the document is written; a larger one grows from there.
const DOCUMENT_CAPACITY: usize = 4096;

impl EntityState {
    /// Decode the stored document `bytes`.
    ///
    /// # Errors
    ///
    /// Returns the [`EntityRefusal`] of a text that is not JSON, of a document
    /// not shaped as an expanded entity, or of one state cannot hold.
    pub fn from_slice(bytes: &[u8]) -> Result<EntityState, EntityRefusal> {
        EntityState::try_from(EntityDocument::from_slice(bytes)?)
    }

    /// Encode the stored document into a byte vector.
    ///
    /// # Errors
    ///
    /// None in practice; the signature carries the serializer's error type.
    pub fn to_vec(&self) -> Result<Vec<u8>, sonic_rs::Error> {
        let mut written = Vec::with_capacity(DOCUMENT_CAPACITY);
        sonic_rs::to_writer(&mut written, self)?;
        Ok(written)
    }

    /// Encode the stored document into a byte vector, the `createdAt` and
    /// `modifiedAt` of every attribute instance at every depth (clause 4.8)
    /// written only when `system_times` includes them, as a representation
    /// that did not ask for `sysAttrs` leaves them out (Table 5.2.14-1). The
    /// times are skipped as the document is written, so nothing of the state
    /// is copied to leave them out.
    ///
    /// # Errors
    ///
    /// None in practice; the signature carries the serializer's error type.
    pub fn to_vec_with(&self, system_times: SysAttrsInclusion) -> Result<Vec<u8>, sonic_rs::Error> {
        sonic_rs::to_vec(&StateOut { state: self, system_times })
    }
}
