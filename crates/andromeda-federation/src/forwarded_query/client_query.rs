//! The query a client sent, as the typed parameters of the operation it is.
//!
//! Clause 4.3.6.1 narrows a forwarded request against what a registration
//! covers, and the three operations that forward (Retrieve Entity, clause
//! 5.7.1; Query Entities, 5.7.2; and the temporal pair, 5.7.3 and 5.7.4) reach
//! that narrowing with three different parameter sets. This is what they have
//! in common: the members the narrowing reads before it knows which operation
//! it is looking at.

use crate::split_entities::SplitEntities;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_body::EvolutionShape;
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    entity_constraint::EntityConstraint,
    filter::Filter,
    name_stage::Written,
    scope::scope_query::ScopeQuery,
};
use andromeda_ngsi_ld_request::{
    entity::GetEntityParams,
    query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters},
};
use std::borrow::Cow;

/// The query a client sent, as the typed parameters of the operation it is.
#[derive(Debug, Clone, Copy)]
pub enum ClientQuery<'a> {
    /// A Query Entities request (clause 5.7.2).
    EntityQuery(&'a EntityQueryParameters),
    /// A Query Entities request this broker makes for the Linked Entities it names
    /// (clause 4.5.23), which carries no `q`. The source walks the levels below them, so
    /// the `join`, `joinLevel` and `containedBy` of the parameters travel as they are.
    LinkedEntityQuery(&'a EntityQueryParameters),
    /// A Retrieve Entity request (clause 5.7.1), carrying the identifier of the
    /// target entity so a per-block narrowing can tell which registration
    /// blocks cover it (clause 4.3.6.3).
    EntityRetrieve {
        /// The identifier of the entity being retrieved.
        id: &'a Identifier,
        /// The retrieval parameters as the client wrote them.
        params: &'a GetEntityParams,
    },
    /// A Query Temporal Evolution of Entities request (clause 5.7.4) a client
    /// sent. Its Linked Entities are walked by this broker once every holder
    /// has answered, so a source is asked to walk them only as far as a `q` it
    /// judges follows them.
    TemporalQuery(&'a TemporalQueryParameters),
    /// A Retrieve Temporal Evolution of an Entity request (clause 5.7.3),
    /// carrying the identifier of the target entity so a per-block narrowing
    /// can tell which registration blocks cover it (clause 4.3.6.3).
    TemporalRetrieve {
        /// The identifier of the entity whose history is retrieved.
        id: &'a Identifier,
        /// The retrieval parameters, in the temporal query model; the members
        /// Table 6.19.3.1-1 does not define are never forwarded.
        params: &'a TemporalQueryParameters,
        /// Who walks the Linked Entities of the retrieved entity.
        traversal: TemporalTraversal,
    },
}

/// Who walks the Linked Entities a temporal retrieval reaches (clause 4.5.23
/// under `temporal_linked_retrieval`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemporalTraversal {
    /// This broker walks them once every holder has answered, so the holder is
    /// asked for the entity alone.
    WalkedHere,
    /// The holder walks the levels below the entity: the continuation of a
    /// walk this broker started, sent only to a holder advertising the
    /// extension.
    Continued,
}

impl<'a> ClientQuery<'a> {
    /// The Linked Entities a query of this broker's own asks for, `None` for any other. It
    /// names each by its identifier, so none but these are in an answer to it.
    pub(crate) fn linked_entities(self) -> Option<&'a [Identifier]> {
        match self {
            ClientQuery::LinkedEntityQuery(params) => params.id.as_deref(),
            ClientQuery::EntityQuery(_) | ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalQuery(_) | ClientQuery::TemporalRetrieve { .. } => None,
        }
    }
}

impl ClientQuery<'_> {
    /// The entity selectors whose union the client asked for (clause 5.2.33).
    ///
    /// A query contributes its structured `entities[]` or the one implicit
    /// selector of its flat parameters. A retrieval is the one selector naming
    /// the entity of its path and the client's type, if any.
    #[must_use]
    pub fn selectors(&self) -> Cow<'_, [EntityConstraint<Written>]> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.selectors(),
            ClientQuery::TemporalQuery(params) => params.selectors(),
            ClientQuery::EntityRetrieve { id, params } => Cow::Owned(vec![EntityConstraint {
                ids: vec![(*id).clone()],
                type_selection: params.entity_type.clone(),
                id_pattern: None,
            }]),
            ClientQuery::TemporalRetrieve { id, .. } => Cow::Owned(vec![EntityConstraint {
                ids: vec![(*id).clone()],
                ..EntityConstraint::default()
            }]),
        }
    }

    /// The entity identifiers the client selected, if the operation has any.
    #[must_use]
    pub fn entity_ids(&self) -> Option<&[Identifier]> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.id.as_deref(),
            ClientQuery::TemporalQuery(params) => params.id.as_deref(),
            ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalRetrieve { .. } => None,
        }
    }

    /// The Temporal Property the client's temporal operation runs on, which
    /// orders the instances of an entity's history; the operations that are
    /// not temporal have none, which reads as the default.
    #[must_use]
    pub fn timeproperty(&self) -> TimeProp {
        match self {
            ClientQuery::TemporalQuery(params) | ClientQuery::TemporalRetrieve { params, .. } => params.timeproperty_or_default(),
            ClientQuery::EntityQuery(_) | ClientQuery::LinkedEntityQuery(_) | ClientQuery::EntityRetrieve { .. } => TimeProp::Observed,
        }
    }

    /// The aggregation methods the client's temporal operation asks for (clause
    /// 4.5.19); the operations that are not temporal ask for none.
    #[must_use]
    pub fn aggr_methods(&self) -> &[AggrMethod] {
        match self {
            ClientQuery::TemporalQuery(params) | ClientQuery::TemporalRetrieve { params, .. } => params.aggr_methods.as_deref().unwrap_or_default(),
            ClientQuery::EntityQuery(_) | ClientQuery::LinkedEntityQuery(_) | ClientQuery::EntityRetrieve { .. } => &[],
        }
    }

    /// The shape the client's temporal operation answers a Temporal Evolution
    /// in (clause 6.3.12); the operations that are not temporal answer none,
    /// which reads as the default.
    #[must_use]
    pub fn evolution_shape(&self) -> EvolutionShape {
        match self {
            ClientQuery::TemporalQuery(params) | ClientQuery::TemporalRetrieve { params, .. } => EvolutionShape::of(params.selected_format()),
            ClientQuery::EntityQuery(_) | ClientQuery::LinkedEntityQuery(_) | ClientQuery::EntityRetrieve { .. } => EvolutionShape::Instances,
        }
    }

    /// The `q` filter the client wrote, as written, if the operation forwards
    /// one: a retrieval carries none (Tables 6.5.3.1-1 and 6.19.3.1-1).
    #[must_use]
    pub const fn q(&self) -> Option<&Filter<Written>> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.q.as_ref(),
            ClientQuery::TemporalQuery(params) => params.q.as_ref(),
            ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalRetrieve { .. } => None,
        }
    }

    /// The `datasetId`s the client selects Attribute instances by (clause
    /// 4.5.5), which every one of the four operations takes.
    #[must_use]
    pub fn dataset_ids(&self) -> Option<&[DatasetSelector]> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.dataset_id.as_deref(),
            ClientQuery::EntityRetrieve { params, .. } => params.dataset_id.as_deref(),
            ClientQuery::TemporalQuery(params) | ClientQuery::TemporalRetrieve { params, .. } => params.dataset_id.as_deref(),
        }
    }

    /// The `datasetId`s a read under `split` selects its registrations by and
    /// asks their sources for.
    ///
    /// Clauses 5.7.2.4 and 5.7.4.4 keep the instances of the named datasets
    /// once the filters and the Attribute list are applied, and under
    /// [`SplitEntities::Split`] those are applied to the merged entities. A
    /// source asked for the named datasets alone would hide from them what it
    /// holds in another one, so a split query carrying one of them names none
    /// and no registration is passed over for the `datasetId`s it lists.
    /// Without any of them nothing reads the instances of another dataset, and
    /// a registration listing none of the named ones has nothing to answer
    /// (clause 5.12). Nor has a retrieval a filter to hide an instance from
    /// (clauses 5.7.1.4 and 5.7.3.4), whatever `split` says. Whether an
    /// auxiliary source takes part, which reads them too, is known once the
    /// registrations have matched
    /// ([`primary_query`](crate::matched_registrations::PhasedRegistrations::primary_query)).
    #[must_use]
    pub fn forwarded_dataset_ids(&self, split: SplitEntities) -> Option<&[DatasetSelector]> {
        let decided_over_every_dataset = match (self, split) {
            (ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params), SplitEntities::Split) => params.selects_over_every_dataset(),
            (ClientQuery::TemporalQuery(params), SplitEntities::Split) => params.selects_over_every_dataset(),
            (ClientQuery::EntityQuery(_) | ClientQuery::LinkedEntityQuery(_) | ClientQuery::TemporalQuery(_), SplitEntities::Complete)
            | (ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalRetrieve { .. }, SplitEntities::Split | SplitEntities::Complete) => false,
        };
        if decided_over_every_dataset { None } else { self.dataset_ids() }
    }

    /// The Scope query the client wrote, if the operation takes one: a
    /// retrieval takes none (Tables 6.5.3.1-1 and 6.19.3.1-1).
    #[must_use]
    pub const fn scope_q(&self) -> Option<&ScopeQuery> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.scope_q.as_ref(),
            ClientQuery::TemporalQuery(params) => params.scope_q.as_ref(),
            ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalRetrieve { .. } => None,
        }
    }

    /// The `splitEntities` the client wrote on a query, `None` when it left
    /// the deployment default in force or the operation is a retrieval, which
    /// has no Scope query to defer.
    #[must_use]
    pub const fn split_entities(&self) -> Option<bool> {
        match self {
            ClientQuery::EntityQuery(params) | ClientQuery::LinkedEntityQuery(params) => params.split_entities,
            ClientQuery::TemporalQuery(params) => params.split_entities,
            ClientQuery::EntityRetrieve { .. } | ClientQuery::TemporalRetrieve { .. } => None,
        }
    }
}
