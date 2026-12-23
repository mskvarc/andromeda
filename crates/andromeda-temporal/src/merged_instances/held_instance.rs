//! The instances a store holds that an answered one may be, handed over with
//! as much of each as settling them reads.

use crate::{error::TemporalError, split_narrowing::EntityRestriction, temporal_invariant::TemporalInvariant};
use andromeda_ngsi_ld_entity::document::{instance_document::InstanceDocument, slot::Slot};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    instance_identity::InstanceIdentity,
    time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_render::temporal::history_row::{HistoryRowRenderError, neutral_row_to_instance};
use chrono::{DateTime, Utc};
use std::{collections::HashMap, mem};

/// What an aggregate reads an instance for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceRole {
    /// It is aggregated, and keys the groups of its Attribute's value.
    Aggregated,
    /// It keys the groups alone.
    KeyAlone,
}

/// An instance held here that an answered one may be.
#[derive(Debug)]
pub struct HeldInstance {
    /// The Attribute it is of.
    attribute_name: AttributeName,
    /// What the aggregate reads it for.
    role: InstanceRole,
    /// As much of it as tells the answered ones apart from it.
    document: InstanceDocument,
}

impl HeldInstance {
    /// The instance `identity` names, of which only a version of the same
    /// `instanceId` was answered: the two instants the merge orders versions by
    /// say which stands.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the stored identity or `observed_at` does
    /// not read.
    pub fn version(
        attribute_name: AttributeName,
        role: InstanceRole,
        identity: InstanceIdentity,
        observed_at: Option<DateTime<Utc>>,
        modified_at: Option<DateTime<Utc>>,
    ) -> Result<HeldInstance, TemporalError> {
        Ok(HeldInstance {
            attribute_name,
            role,
            document: version_document(identity, observed_at, modified_at)?,
        })
    }

    /// The instance `row` holds, which one answered without an `instanceId` is
    /// compared with.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the stored row does not read as the
    /// instance it recorded.
    pub fn whole(row: TemporalHistoryRow, role: InstanceRole) -> Result<HeldInstance, TemporalError> {
        // clone: the row moves into the instance it renders
        let attribute_name = row.attribute_name.clone();
        Ok(HeldInstance {
            attribute_name,
            role,
            document: whole_document(row)?,
        })
    }

    /// Whether the instance, handed over whole, meets `restriction`.
    #[must_use]
    pub fn meets(&self, restriction: EntityRestriction<'_>) -> bool {
        restriction.keeps(&self.attribute_name, &self.document)
    }
}

/// The instance `identity` names with the two instants that order its versions
/// (clause 4.5.5.3), and nothing else of it.
///
/// # Errors
///
/// Returns [`TemporalError`] when the stored identity or `observed_at` does not
/// read.
pub(crate) fn version_document(
    identity: InstanceIdentity,
    observed_at: Option<DateTime<Utc>>,
    modified_at: Option<DateTime<Utc>>,
) -> Result<InstanceDocument, TemporalError> {
    let unreadable = |error| TemporalError::from(TemporalInvariant::RenderedInstance(error));
    let instance_id = identity
        .into_identifier()
        .map_err(|error| unreadable(HistoryRowRenderError::InstanceId(error)))?;
    let observed_at = observed_at
        .map(NgsiLdDateTime::normalise)
        .transpose()
        .map_err(|error| unreadable(HistoryRowRenderError::Instant(error)))?;
    Ok(InstanceDocument::builder()
        .instance_id(Some(instance_id))
        .observed_at(observed_at.map(Slot::Set))
        .modified_at(modified_at.map(SystemInstant::new))
        .build())
}

/// The instance `row` recorded.
///
/// # Errors
///
/// Returns [`TemporalError`] when the stored row does not read as it.
pub(crate) fn whole_document(row: TemporalHistoryRow) -> Result<InstanceDocument, TemporalError> {
    neutral_row_to_instance(row).map_err(|error| TemporalError::from(TemporalInvariant::RenderedInstance(error)))
}

/// The instance `identity` names with the two instants that order its versions
/// (clause 4.5.5.3), and nothing else of it.
///
/// # Errors
///
/// Returns [`TemporalError`] when the stored identity or `observed_at` no longer
/// reads.
pub(crate) fn version_document(
    identity: InstanceIdentity,
    observed_at: Option<DateTime<Utc>>,
    modified_at: Option<DateTime<Utc>>,
) -> Result<InstanceDocument, TemporalError> {
    let unreadable = |error| TemporalError::from(TemporalInvariant::RenderedInstance(error));
    let instance_id = identity
        .into_identifier()
        .map_err(|error| unreadable(HistoryRowRenderError::InstanceId(error)))?;
    let observed_at = observed_at
        .map(NgsiLdDateTime::normalise)
        .transpose()
        .map_err(|error| unreadable(HistoryRowRenderError::Instant(error)))?;
    Ok(InstanceDocument::builder()
        .instance_id(Some(instance_id))
        .observed_at(observed_at.map(Slot::Set))
        .modified_at(modified_at.map(SystemInstant::new))
        .build())
}

/// The instance `row` recorded.
///
/// # Errors
///
/// Returns [`TemporalError`] when the stored row no longer reads as it.
pub(crate) fn whole_document(row: TemporalHistoryRow) -> Result<InstanceDocument, TemporalError> {
    neutral_row_to_instance(row).map_err(|error| TemporalError::from(TemporalInvariant::RenderedInstance(error)))
}

/// The held instances of each Attribute, by what they are read for.
#[derive(Default)]
pub(super) struct HeldParts {
    /// Those aggregated.
    pub(super) aggregated: HashMap<AttributeName, HeldOfAttribute>,
    /// Those that key the groups alone.
    pub(super) keys: HashMap<AttributeName, HeldOfAttribute>,
}

impl HeldParts {
    /// Take `instance`, handed over at `position`.
    pub(super) fn take(&mut self, position: usize, instance: HeldInstance) {
        let HeldInstance {
            attribute_name,
            role,
            document,
        } = instance;
        let part = match role {
            InstanceRole::Aggregated => &mut self.aggregated,
            InstanceRole::KeyAlone => &mut self.keys,
        };
        part.entry(attribute_name).or_default().push(position, document);
    }
}

/// The held instances of one Attribute.
#[derive(Default)]
pub(super) struct HeldOfAttribute {
    /// Where each was handed over.
    pub(super) positions: Vec<usize>,
    /// The instances, in the order of `positions`.
    pub(super) documents: Vec<InstanceDocument>,
}

impl HeldOfAttribute {
    /// Add `document`, handed over at `position`.
    fn push(&mut self, position: usize, document: InstanceDocument) {
        self.positions.push(position);
        self.documents.push(document);
    }

    /// Keep the instances `keep` admits, given where each was handed over.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(usize, &InstanceDocument) -> bool) {
        for (position, document) in mem::take(&mut self.positions).into_iter().zip(mem::take(&mut self.documents)) {
            if keep(position, &document) {
                self.push(position, document);
            }
        }
    }
}
