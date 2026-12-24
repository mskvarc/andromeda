//! Narrowing the merged instances of every entity a Context Source
//! contributed to a split temporal query (clause 5.7.4.4).
//!
//! The last step of clause 5.7.4.4 includes only the instances "which meet the
//! temporal, query and geoquery restrictions", as [`InstanceRestriction`]
//! states the rule. Under `splitEntities` the restrictions are decided once
//! the parts are aggregated, so the store keeps every row of a contributed
//! entity and its merged instances are narrowed here. Each instance of a
//! narrowed Attribute is read on its own by the leaves that read that
//! Attribute, and every other leaf holds as it held over the entity's
//! gathered parts when the settlement judged them.
//!
//! A Scope query is no such restriction (clause 4.19), but the Scope that met it is
//! part of the entity: the one clause 4.18 has in force when the window opens, the
//! latest any part holds, or one a part holds inside the window, whichever parts
//! answered the window.
//!
//! An entity the narrowing leaves no instance stays, as the store answers one
//! held here whole: its parts selected it before any instance was left out, and
//! the last step decides what its representation includes, not whether it is
//! answered.

use crate::{
    hop_targets::{HopReading, HopTargets},
    reduced_instance::ReducedInstance,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{
    temporal_document::{MergeMode, TemporalDocument},
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::{
    split_filter::LeafTruths,
    temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities, instance_restriction::InstanceRestriction},
};
use andromeda_ngsi_ld_query_evaluation::split_filter::leaf_truths;
use std::collections::HashMap;

/// What narrowing the instances of the contributed entities a split query
/// kept reads: the query, the entities its hops reach, and the truth of every
/// leaf over each entity's gathered parts.
#[derive(Debug)]
pub struct SplitNarrowing {
    /// The query whose `q` and geo-query narrow the instances, boxed so a
    /// settlement stays small beside the verdicts that carry it.
    compiled: Box<CompiledTemporalQuery>,
    /// The entities the Query Terms' hops reach, read over the window.
    hops: HopReading,
    /// The truth of every leaf over the gathered parts of each contributed
    /// entity.
    truths: HashMap<Identifier, LeafTruths>,
    /// The Scope events of each contributed entity in effect in the window, as a
    /// part of the entity; empty for a query that reads no Scope.
    scopes: HashMap<Identifier, TemporalDocument>,
}

impl SplitNarrowing {
    /// The narrowing `compiled` makes, its hops reaching what `hops` read,
    /// over entities whose gathered parts hold the leaves as `truths` says and the
    /// Scopes `scopes` in effect in the window.
    pub(crate) fn new(
        compiled: CompiledTemporalQuery,
        hops: HopReading,
        (truths, scopes): (HashMap<Identifier, LeafTruths>, HashMap<Identifier, TemporalDocument>),
    ) -> SplitNarrowing {
        SplitNarrowing {
            compiled: Box::new(compiled),
            hops,
            truths,
            scopes,
        }
    }

    /// Keep, of every entity of `entities` a source contributed to, the
    /// instances that meet the query and geoquery restrictions, and give it the
    /// Scopes it had in the window. An entity no
    /// source contributed to was narrowed by the store and is left as it is, and
    /// so is an aggregated one, which is rendered from its narrowed instances.
    pub fn narrow(&self, entities: &mut [TemporalHistory], contributed: &ContributedEntities) {
        self.join_scopes(entities);
        let restriction = InstanceRestriction::of(&self.compiled.entities);
        let attributes = restriction.narrowed_attributes();
        if attributes.is_empty() {
            return;
        }
        for history in entities {
            match history {
                TemporalHistory::Instances(document) if document.id().is_some_and(|entity_id| contributed.contains(entity_id)) => {
                    rule.narrow(document);
                }
                TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => {}
            }
        }
    }

    /// The rule the merged instances of every entity are kept by, set up once
    /// for all of them.
    pub(crate) fn rule(&self) -> MergedRestriction<'_> {
        let restriction = InstanceRestriction::of(&self.compiled.entities);
        MergedRestriction {
            attributes: restriction.narrowed_attributes(),
            restriction,
            linked: HopTargets::of(&self.hops, self.compiled.window),
            narrowing: self,
        }
    }

    /// Put the Scopes in effect in the window beside the ones each of `entities`
    /// holds, of which the one in force when the window opened ends every older one.
    fn join_scopes(&self, entities: &mut [TemporalHistory]) {
        let window = self.compiled.window;
        for history in entities {
            let TemporalHistory::Instances(document) = history else {
                continue;
            };
            if let Some(scope) = document.id().and_then(|entity_id| self.scopes.get(entity_id)) {
                let scope = scope.clone(); // clone: the narrowing is made of a page at a time
                document.merge(scope, MergeMode::Inclusive, window.timeproperty);
                document.retain_valid_scope(window);
            }
        }
    }
}

impl SplitNarrowing {
    /// Put the Scope in force when the window opened beside the ones each of
    /// `entities` holds, which it ends where they were set before it.
    fn join_scopes(&self, entities: &mut [TemporalHistory]) {
        let window = self.compiled.window;
        for history in entities {
            let TemporalHistory::Instances(document) = history else {
                continue;
            };
            if let Some(scope) = document.id().and_then(|entity_id| self.scopes.get(entity_id)) {
                let scope = scope.clone(); // clone: the narrowing is made of a page at a time
                document.merge(scope, MergeMode::Inclusive, window.timeproperty);
                document.retain_valid_scope(window);
            }
        }
    }
}

/// One narrowing of the contributed documents, set up once for all of them.
struct DocumentNarrowing<'n> {
    /// The rule the instances are kept by.
    restriction: InstanceRestriction<'n>,
    /// The Attributes the rule narrows.
    attributes: Vec<&'n AttributeIri>,
    /// The entities the hops reach.
    linked: HopTargets<'n>,
    /// The query and the truths over the gathered parts.
    narrowing: &'n SplitNarrowing,
}

impl MergedRestriction<'_> {
    /// The rule for the instances of the entity `entity_id`, of the types
    /// `types`.
    pub(crate) fn of_entity<'e>(&'e self, entity_id: Option<&Identifier>, types: &'e [EntityTypeName]) -> EntityRestriction<'e> {
        EntityRestriction {
            rule: self,
            truths: entity_id.and_then(|entity_id| self.narrowing.truths.get(entity_id)).unwrap_or(&NOTHING_HOLDS),
            types,
        }
    }

    /// Keep the instances of `document` that meet the restriction.
    fn narrow(&self, document: &mut TemporalDocument) {
        // clone: the entity is named while its instances are narrowed in place
        let (entity_id, types) = (document.id().cloned(), document.types().to_vec());
        let restriction = self.of_entity(entity_id.as_ref(), &types);
        document.narrow_instances(|name, instance| restriction.keeps(name, instance));
    }
}

/// The truths of the leaves over an entity whose parts hold nothing.
static NOTHING_HOLDS: LeafTruths = LeafTruths::from_vec(Vec::new());

/// The rule the merged instances of one contributed entity are kept by.
#[derive(Debug, Clone, Copy)]
pub struct EntityRestriction<'e> {
    /// The rule of the query.
    rule: &'e MergedRestriction<'e>,
    /// The truth of every leaf over the gathered parts of the entity.
    truths: &'e LeafTruths,
    /// The types of the entity, which a hop guard reads.
    types: &'e [EntityTypeName],
}

impl<'e> EntityRestriction<'e> {
    /// Whether `instance`, of the Attribute `name`, meets the restriction.
    #[must_use]
    pub fn keeps(&self, name: &AttributeName, instance: &InstanceDocument) -> bool {
        let MergedRestriction {
            restriction,
            attributes,
            linked,
            narrowing,
        } = self.rule;
        let Some(attribute) = attributes.iter().copied().find(|attribute| attribute.as_str() == name.as_str()) else {
            return true;
        };
        let reduced = ReducedInstance {
            attribute,
            instance,
            types: self.types,
            window: narrowing.compiled.window,
        };
        restriction.keeps(attribute, self.truths, &leaf_truths(&restriction.filter(), &reduced, linked))
    }

    /// Whether each leaf of the filters holds over the gathered parts of the
    /// entity, which says of an instance what the leaves that read other
    /// Attributes than its own do.
    #[must_use]
    pub const fn truths(&self) -> &'e LeafTruths {
        self.truths
    }

    /// The Relationships a filter follows out of the entity. Which of their
    /// instances meet it only [`Self::keeps`] tells: what they link to was read
    /// from every holder.
    #[must_use]
    pub fn followed(&self) -> Vec<&'e AttributeIri> {
        self.rule.restriction.crossed_attributes()
    }
}

#[cfg(test)]
mod tests;
