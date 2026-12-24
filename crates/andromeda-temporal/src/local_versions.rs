//! The versions this broker holds of the instances its Context Sources answered,
//! and which of the two stands (clauses 4.5.5.3, 5.7.3.4 and 5.7.4.4).
//!
//! The merged entity has one version of an instance several holders have under one
//! `instanceId`, and the filters of a split query, the `datasetId`s and `lastN`
//! read the merged entity. The part held here stays in the store, which applies
//! all three as it reads the part. The versions it holds of the answered
//! instances are therefore looked up apart where one of the three comes between:
//! an answered instance this broker holds a later version of is none of the
//! entity, and a held one a source has a later version of decides no filter.
//!
//! What a source leaves out of its own part it answers nothing of, so its later
//! version of an instance held here is not known. Clause 5.7.3.4 merges the
//! "remote Attribute data" that is "received", and no request asks a source for
//! the instances an `instanceId` names.

use crate::{
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    merged_instances::held_instance::version_document,
    port::{
        held_version_reader::SettlingVersions,
        read_scope::{ScopeReach, TemporalReadScope},
    },
    query_reading::QueryReading,
    service::TemporalService,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, instance_identity::InstanceIdentity};
use andromeda_ngsi_ld_model::temporal::temporal_document::{TemporalDocument, held_versions::HeldVersions};
use andromeda_ngsi_ld_query::projection::attrs_selection::AttrsAdmission;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::collections::HashSet;

/// The instances of one Attribute of an entity whose held versions are looked
/// for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoughtVersions {
    /// The entity.
    pub entity_id: Identifier,
    /// The Attribute.
    pub attribute_name: AttributeName,
    /// The `instanceId`s of the instances.
    pub identities: Vec<InstanceIdentity>,
}

/// A version held here of an instance that was looked for.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldVersion {
    /// The entity it is of.
    entity_id: Identifier,
    /// The Attribute it is of.
    attribute_name: AttributeName,
    /// Its `instanceId` and the two instants that order the versions of it.
    document: InstanceDocument,
    /// What names it among the observations held.
    observation: TemporalObservationIdentity,
}

impl HeldVersion {
    /// The version of the instance `identity` names, of the Attribute
    /// `attribute_name` of the entity `entity_id`, held as `observation` with the
    /// `observedAt` and the `modifiedAt` of `recency`.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the stored identity or `observedAt` no
    /// longer reads.
    pub fn new(
        (entity_id, attribute_name): (Identifier, AttributeName),
        identity: InstanceIdentity,
        (observed_at, modified_at): (Option<DateTime<Utc>>, Option<DateTime<Utc>>),
        observation: TemporalObservationIdentity,
    ) -> Result<HeldVersion, TemporalError> {
        Ok(HeldVersion {
            entity_id,
            attribute_name,
            document: version_document(identity, observed_at, modified_at)?,
            observation,
        })
    }
}

/// The versions held here of the instances the sources answered.
#[derive(Debug, Default)]
pub(crate) struct LocalVersions {
    /// Each of them.
    held: Vec<HeldVersion>,
    /// The same, as the merge settles an answer with them.
    versions: HeldVersions,
}

/// The versions held here that a later one of a source stands in place of.
#[derive(Debug, Default)]
pub(crate) struct ReplacedVersions<'v>(Vec<&'v HeldVersion>);

impl LocalVersions {
    /// The versions `held`.
    pub(crate) fn of(held: Vec<HeldVersion>) -> LocalVersions {
        let mut versions = HeldVersions::default();
        for version in &held {
            versions.add(&version.entity_id, &version.attribute_name, &version.document);
        }
        LocalVersions { held, versions }
    }

    /// What the merge settles an answer with.
    pub(crate) const fn versions(&self) -> &HeldVersions {
        &self.versions
    }

    /// The same, once nothing else is asked of them.
    pub(crate) fn into_versions(self) -> HeldVersions {
        self.versions
    }

    /// Those an instance of `answered`, parts the sources answered, stands in
    /// place of.
    pub(crate) fn replaced_by<'p>(&self, answered: impl Iterator<Item = &'p TemporalDocument>) -> ReplacedVersions<'_> {
        if self.held.is_empty() {
            return ReplacedVersions::default();
        }
        let mut later: HashSet<(&Identifier, &AttributeName, &Identifier)> = HashSet::new();
        for part in answered {
            let Some(entity_id) = part.id() else {
                continue;
            };
            let named = part.instances().filter_map(|(name, instance)| Some((name, instance, instance.instance_id()?)));
            later.extend(
                named
                    .filter(|(name, instance, _)| self.versions.give_way_to(entity_id, name, instance))
                    .map(|(name, _, instance_id)| (entity_id, name, instance_id)),
            );
        }
        let replaced = |version: &&HeldVersion| {
            version
                .document
                .instance_id()
                .is_some_and(|instance_id| later.contains(&(&version.entity_id, &version.attribute_name, instance_id)))
        };
        ReplacedVersions(self.held.iter().filter(replaced).collect())
    }
}

impl ReplacedVersions<'_> {
    /// What names each among the observations held.
    pub(crate) fn observations(&self) -> Vec<TemporalObservationIdentity> {
        self.0.iter().map(|version| version.observation).collect()
    }

    /// Leave them out of `part`, instances held here of an entity.
    pub(crate) fn leave_out_of(&self, part: &mut TemporalDocument) {
        let of_the_entity = self.0.iter().filter(|version| part.id() == Some(&version.entity_id));
        let replaced: HashSet<(&AttributeName, &Identifier)> = of_the_entity
            .filter_map(|version| Some((&version.attribute_name, version.document.instance_id()?)))
            .collect();
        if !replaced.is_empty() {
            part.narrow_instances(|name, instance| instance.instance_id().is_none_or(|instance_id| !replaced.contains(&(name, instance_id))));
        }
    }
}

impl TemporalService {
    /// The versions `settling` admits of the instances `sought` names, held in
    /// `scope`. Nothing is read where it names none.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the versions cannot be read.
    pub(crate) async fn local_versions(
        &self,
        scope: &TemporalReadScope<'_>,
        settling: SettlingVersions<'_>,
        sought: Vec<SoughtVersions>,
    ) -> Result<LocalVersions, TemporalError> {
        if sought.is_empty() {
            return Ok(LocalVersions::default());
        }
        self.version_reader.held_versions(scope, settling, sought).await.map(LocalVersions::of)
    }

    /// The versions the merge settles `answered` with, what the sources answered
    /// `params`, read as `reading` says, of the entities this broker selected a part
    /// of, where that part may lack one; none where it lacks none. Each holder has
    /// read the filters of `params` over its own part.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when `params` does not compile, which validation has
    /// already ruled out, or the versions cannot be read.
    pub async fn versions_beside_the_part<'p>(
        &self,
        target: &ContextTarget,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        answered: impl Iterator<Item = &'p TemporalDocument>,
    ) -> Result<HeldVersions, TemporalError> {
        if !params.withholds_versions() {
            return Ok(HeldVersions::default());
        }
        let sought = sought_versions(answered);
        if sought.is_empty() {
            return Ok(HeldVersions::default());
        }
        let filtered = if params.filters_instances() {
            Some(self.compile_temporal_query(params, reading, AttrsAdmission::ReifiedScopeAdmitted).await?)
        } else {
            None
        };
        let settling = match &filtered {
            Some(compiled) => SettlingVersions::KeptHere(compiled),
            None => SettlingVersions::InWindow(params.window()?),
        };
        let scope = self.reader.read_scope(target, ScopeReach::Every).await?;
        self.local_versions(&scope, settling, sought).await.map(LocalVersions::into_versions)
    }
}

/// The instances of `answered` that carry an `instanceId`, by the entity and the
/// Attribute they are of. A Scope event carries none (clause 4.5.6).
pub(crate) fn sought_versions<'p>(answered: impl Iterator<Item = &'p TemporalDocument>) -> Vec<SoughtVersions> {
    let mut sought: IndexMap<(&Identifier, &AttributeName), Vec<InstanceIdentity>> = IndexMap::new();
    for part in answered {
        let Some(entity_id) = part.id() else {
            continue;
        };
        for (attribute_name, instance) in part.axis_instances() {
            // clone: the store binds the identifiers it looks for
            if let Some(instance_id) = instance.instance_id().cloned() {
                sought
                    .entry((entity_id, attribute_name))
                    .or_default()
                    .push(InstanceIdentity::from_identifier(instance_id));
            }
        }
    }
    sought
        .into_iter()
        .map(|((entity_id, attribute_name), identities)| SoughtVersions {
            // clone: the store binds the names it looks for
            entity_id: entity_id.clone(),
            attribute_name: attribute_name.clone(),
            identities,
        })
        .collect()
}

#[cfg(test)]
mod tests;
