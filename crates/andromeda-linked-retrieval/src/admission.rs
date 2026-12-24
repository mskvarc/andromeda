//! Where a request may reference a Linked Entity (ETSI GS CIM 009 v1.9.1
//! clauses 5.6.21.4, 5.7.1.4, 5.7.2.4, 5.7.3.4, 5.7.4.4, 5.8.1.4, 5.14.4.4 and
//! 5.14.5.4).
//!
//! Three request members can reach across a Relationship into another entity:
//! a clause 4.21 sub-projection in `pick`/`omit`, which says how that entity
//! renders; a clause 4.9 `rel{...}` hop in `q`, which asks a question about it;
//! and a retrieving `join`, which asks for it. The specification states one
//! rule per operation for them, and [`admit`] is that rule, written once:
//!
//! - Retrieve Entity, Query Entities and the Entity Map for Query Entities
//!   bound a nesting and a hop by `join`/`joinLevel` (clauses 5.7.1.4, 5.7.2.4,
//!   5.14.4.4): without a retrieving join there is no Linked Entity to reach,
//!   and a reference deeper than the traversal walks is a "too deep query".
//! - Purge Entities refuses both outright (clause 5.6.21.4).
//! - The temporal operations refuse all three (clauses 5.7.3.4, 5.7.4.4,
//!   5.14.5.4), unless the `temporal_linked_retrieval` extension is enabled,
//!   when they follow the Core rule above.
//! - Subscriptions admit every reference (clause 5.8.1.4 adds a Subscription
//!   that passes the clause 5.2.12 checks, none of which bounds them).
//! - Query Context Source Registrations admits every hop of its `q`, which
//!   clause 5.10.2.3 reads only to name the Attributes a query is about: no
//!   clause bounds it, and discovery takes no `join`.
//! - The temporal delete-by-query extension refuses a hop as Purge Entities
//!   does: it takes the entity selection of a temporal query, which bounds a
//!   hop by a `join` the delete does not take.
//!
//! `@none` is the parameter's own default (clause 4.5.23 says "By default, it
//! will be '@none'"), so writing it means no more than leaving the parameter
//! out, and `joinLevel` is "only applicable if join parameter is 'flat', or
//! 'inline'" (Table 6.5.3.1-1). A request with `@none` therefore declares no
//! traversal at all, and a `joinLevel` beside it is a parameter incompatible
//! with the request, refused at every operation but a Subscription (clause
//! 6.3.20). So is a `containedBy` without a `joinLevel`, which the same tables
//! make "Only applicable if joinLevel is present". Clause 5.8.1.4 checks a Subscription against the data types,
//! cardinalities and restrictions of clause 5.2.12, and the applicability of
//! `joinLevel` is none of them.

use crate::join::traversal_depth;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{filter::Filter, name_stage::NameStage, projection::written_projection_term::WrittenProjectionTerm};
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use derive_more::{Display, From};
use std::num::NonZeroU32;
use thiserror::Error;
use typed_builder::TypedBuilder;

/// Whether a temporal operation runs as the specification states it or with
/// the `temporal_linked_retrieval` extension enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemporalJoin {
    /// Clauses 5.7.3.4, 5.7.4.4 and 5.14.5.4: no Linked Entity retrieval.
    Spec,
    /// The extension: the Core rule of clauses 5.7.1.4 and 5.7.2.4 applies.
    Extended,
}

/// The operation a request is, as far as Linked Entity retrieval cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display)]
pub enum LinkedOperation {
    /// Retrieve Entity (clause 5.7.1).
    #[display("Retrieve Entity")]
    RetrieveEntity,
    /// Query Entities (clause 5.7.2).
    #[display("Query Entities")]
    QueryEntities,
    /// Entity Map creation for Query Entities (clause 5.14.4).
    #[display("Entity Map for Query Entities")]
    EntityMapQuery,
    /// Purge Entities (clause 5.6.21).
    #[display("Purge Entities")]
    PurgeEntities,
    /// Retrieve Temporal Evolution of an Entity (clause 5.7.3).
    #[display("Retrieve Temporal Evolution of an Entity")]
    RetrieveTemporal(TemporalJoin),
    /// Query Temporal Evolution of Entities (clause 5.7.4).
    #[display("Query Temporal Evolution of Entities")]
    QueryTemporal(TemporalJoin),
    /// Entity Map creation for Query Temporal Evolution (clause 5.14.5).
    #[display("Entity Map for Query Temporal Evolution of Entities")]
    EntityMapTemporalQuery(TemporalJoin),
    /// Create or Update Subscription (clauses 5.8.1, 5.8.2).
    #[display("Subscription")]
    Subscription,
    /// Query Context Source Registrations (clause 5.10.2).
    #[display("Query Context Source Registrations")]
    QueryRegistrations,
    /// The temporal delete-by-query extension, which deletes the history of
    /// the entities a temporal query's selection names.
    #[display("temporal delete-by-query")]
    TemporalDeleteByQuery,
}

/// A request member that reaches into a Linked Entity's members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
pub enum ReachingMember {
    /// A `pick` or `omit` term carrying a clause 4.21 sub-projection.
    #[display("pick/omit select Linked Entity members")]
    Projection,
    /// A `q` query term whose attribute path crosses a Relationship.
    #[display("q traverses a Linked Entity")]
    Filter,
}

/// A request member that references a Linked Entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, From)]
pub enum LinkedMember {
    /// A member that reaches into a Linked Entity's members.
    #[display("{_0}")]
    Reaching(ReachingMember),
    /// A `join` of `flat` or `inline`, which asks for the Linked Entities.
    #[display("join asks to retrieve Linked Entities")]
    Join,
}

/// One Linked Entity reference a request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedReference {
    /// The deepest clause 4.21 nesting of `pick` and `omit`.
    Projection {
        /// How many Relationship hops the deepest nested term crosses.
        depth: NonZeroU32,
    },
    /// The deepest clause 4.9 hop chain of `q`.
    Filter {
        /// How many Relationship hops the deepest chain crosses.
        depth: NonZeroU32,
    },
    /// A retrieving `join` (`flat` or `inline`).
    JoinRequest,
}

impl LinkedReference {
    /// The projection reference `pick` and `omit` carry, if either nests.
    #[must_use]
    pub fn of_projection(pick: Option<&[WrittenProjectionTerm]>, omit: Option<&[WrittenProjectionTerm]>) -> Option<LinkedReference> {
        let depth = pick
            .unwrap_or_default()
            .iter()
            .chain(omit.unwrap_or_default())
            .map(WrittenProjectionTerm::linked_depth)
            .max()?;
        NonZeroU32::new(depth).map(|depth| LinkedReference::Projection { depth })
    }

    /// The filter reference `q` carries, if it hops.
    #[must_use]
    pub fn of_filter<S: NameStage>(q: Option<&Filter<S>>) -> Option<LinkedReference> {
        LinkedReference::filter_depth(q).map(|depth| LinkedReference::Filter { depth })
    }

    /// How many Relationships the deepest path of `q` crosses, which is the least
    /// `joinLevel` it is admitted beside; `None` when it crosses none.
    #[must_use]
    pub fn filter_depth<S: NameStage>(q: Option<&Filter<S>>) -> Option<NonZeroU32> {
        NonZeroU32::new(q.map_or(0, Filter::linked_depth))
    }

    /// The join reference `join` carries, if it retrieves.
    #[must_use]
    pub const fn of_join(join: Option<JoinMode>) -> Option<LinkedReference> {
        match join {
            Some(JoinMode::Flat | JoinMode::Inline) => Some(LinkedReference::JoinRequest),
            Some(JoinMode::None) | None => None,
        }
    }

    /// The request member this reference is.
    #[must_use]
    pub const fn member(self) -> LinkedMember {
        match self {
            LinkedReference::Projection { .. } => LinkedMember::Reaching(ReachingMember::Projection),
            LinkedReference::Filter { .. } => LinkedMember::Reaching(ReachingMember::Filter),
            LinkedReference::JoinRequest => LinkedMember::Join,
        }
    }
}

/// A Linked Entity reference the operation does not admit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AdmissionError {
    /// The operation retrieves no Linked Entity at all.
    #[error("{operation} does not retrieve Linked Entities, but {member}")]
    NotRetrievable {
        /// The operation the request is.
        operation: LinkedOperation,
        /// The member that referenced a Linked Entity.
        member: LinkedMember,
    },
    /// The member reaches into a Linked Entity, but the request asks for no
    /// retrieving join.
    #[error("{0}, but the request asks for no join to retrieve them")]
    WithoutJoin(ReachingMember),
    /// The member reaches deeper than the requested traversal walks.
    #[error("{member} {depth} Relationship(s) deep, beyond joinLevel={join_level}")]
    DeeperThanJoinLevel {
        /// The member that reaches too deep.
        member: ReachingMember,
        /// How many Relationship hops it crosses.
        depth: NonZeroU32,
        /// How many hops the requested traversal walks.
        join_level: NonZeroU32,
    },
    /// `joinLevel` was sent while `join` asked for no traversal to bound.
    #[error("joinLevel is only applicable if the join parameter is 'flat' or 'inline'")]
    JoinLevelWithoutJoin,
    /// `containedBy` was sent without the `joinLevel` it is applicable beside.
    #[error("containedBy is only applicable if joinLevel is present")]
    ContainedByWithoutJoinLevel,
}

/// Admit one Linked Entity reference of a request for `operation`.
///
/// # Errors
///
/// Returns [`AdmissionError::NotRetrievable`] when the operation retrieves no
/// Linked Entity, [`AdmissionError::WithoutJoin`] when a nesting or a hop
/// meets no retrieving join, and [`AdmissionError::DeeperThanJoinLevel`] when
/// it reaches past the traversal.
pub fn admit(operation: LinkedOperation, reference: LinkedReference, join: Option<JoinMode>, join_level: Option<NonZeroU32>) -> Result<(), AdmissionError> {
    match (operation, reference) {
        (LinkedOperation::Subscription | LinkedOperation::QueryRegistrations, _)
        | (
            LinkedOperation::RetrieveEntity
            | LinkedOperation::QueryEntities
            | LinkedOperation::EntityMapQuery
            | LinkedOperation::PurgeEntities
            | LinkedOperation::TemporalDeleteByQuery
            | LinkedOperation::RetrieveTemporal(TemporalJoin::Extended)
            | LinkedOperation::QueryTemporal(TemporalJoin::Extended)
            | LinkedOperation::EntityMapTemporalQuery(TemporalJoin::Extended),
            LinkedReference::JoinRequest,
        ) => Ok(()),
        (LinkedOperation::PurgeEntities | LinkedOperation::TemporalDeleteByQuery, LinkedReference::Projection { .. } | LinkedReference::Filter { .. })
        | (
            LinkedOperation::RetrieveTemporal(TemporalJoin::Spec)
            | LinkedOperation::QueryTemporal(TemporalJoin::Spec)
            | LinkedOperation::EntityMapTemporalQuery(TemporalJoin::Spec),
            _,
        ) => Err(AdmissionError::NotRetrievable {
            operation,
            member: reference.member(),
        }),
        (
            LinkedOperation::RetrieveEntity
            | LinkedOperation::QueryEntities
            | LinkedOperation::EntityMapQuery
            | LinkedOperation::RetrieveTemporal(TemporalJoin::Extended)
            | LinkedOperation::QueryTemporal(TemporalJoin::Extended)
            | LinkedOperation::EntityMapTemporalQuery(TemporalJoin::Extended),
            LinkedReference::Projection { depth },
        ) => within_join(ReachingMember::Projection, depth, join, join_level),
        (
            LinkedOperation::RetrieveEntity
            | LinkedOperation::QueryEntities
            | LinkedOperation::EntityMapQuery
            | LinkedOperation::RetrieveTemporal(TemporalJoin::Extended)
            | LinkedOperation::QueryTemporal(TemporalJoin::Extended)
            | LinkedOperation::EntityMapTemporalQuery(TemporalJoin::Extended),
            LinkedReference::Filter { depth },
        ) => within_join(ReachingMember::Filter, depth, join, join_level),
    }
}

/// The Linked Entity references of one request.
#[derive(Debug, Clone, Copy, Default, TypedBuilder)]
#[builder(field_defaults(default = Default::default()))]
pub struct LinkedRequest<'r> {
    /// The clause 4.21 `pick` terms.
    pub pick: Option<&'r [WrittenProjectionTerm]>,
    /// The clause 4.21 `omit` terms.
    pub omit: Option<&'r [WrittenProjectionTerm]>,
    /// The clause 4.5.23 `join`.
    pub join: Option<JoinMode>,
    /// The clause 4.5.23 `joinLevel`.
    pub join_level: Option<NonZeroU32>,
    /// The clause 4.5.23 `containedBy`.
    pub contained_by: Option<&'r [Identifier]>,
}

/// Admit every Linked Entity reference of `request` for `operation`: the
/// `joinLevel`, then the `containedBy`, then the retrieving `join`, then the
/// projection. The hops of a `q` are admitted by [`FilterHops`], which every
/// `q` pipeline runs once, where it validates its request.
///
/// [`FilterHops`]: crate::filter_hops::FilterHops
///
/// # Errors
///
/// Returns [`AdmissionError::JoinLevelWithoutJoin`] when a `joinLevel` meets
/// no retrieving `join` and [`AdmissionError::ContainedByWithoutJoinLevel`]
/// when a `containedBy` meets no `joinLevel`, both at any operation but a
/// Subscription, otherwise the first [`AdmissionError`] [`admit`] raises.
pub fn admit_request(operation: LinkedOperation, request: &LinkedRequest<'_>) -> Result<(), AdmissionError> {
    admit_join_level(operation, request.join, request.join_level)?;
    admit_contained_by(operation, request.contained_by, request.join_level)?;
    [
        LinkedReference::of_join(request.join),
        LinkedReference::of_projection(request.pick, request.omit),
    ]
    .into_iter()
    .flatten()
    .try_for_each(|reference| admit(operation, reference, request.join, request.join_level))
}

/// Admit a `joinLevel` for `operation`: it bounds a traversal only a `join` of
/// `flat` or `inline` asks for, and a Subscription keeps it whatever its join.
///
/// # Errors
///
/// Returns [`AdmissionError::JoinLevelWithoutJoin`] when `join_level` is set,
/// `join` asks for no traversal and the operation is no Subscription.
const fn admit_join_level(operation: LinkedOperation, join: Option<JoinMode>, join_level: Option<NonZeroU32>) -> Result<(), AdmissionError> {
    match (operation, join, join_level) {
        (LinkedOperation::Subscription, _, _) | (_, Some(JoinMode::Flat | JoinMode::Inline), _) | (_, _, None) => Ok(()),
        (
            LinkedOperation::RetrieveEntity
            | LinkedOperation::QueryEntities
            | LinkedOperation::EntityMapQuery
            | LinkedOperation::PurgeEntities
            | LinkedOperation::QueryRegistrations
            | LinkedOperation::TemporalDeleteByQuery
            | LinkedOperation::RetrieveTemporal(_)
            | LinkedOperation::QueryTemporal(_)
            | LinkedOperation::EntityMapTemporalQuery(_),
            Some(JoinMode::None) | None,
            Some(_),
        ) => Err(AdmissionError::JoinLevelWithoutJoin),
    }
}

/// Admit a `containedBy` for `operation`: Tables 6.4.3.2-1 and 6.5.3.1-1 make
/// it "Only applicable if joinLevel is present", and a Subscription carries
/// none.
///
/// # Errors
///
/// Returns [`AdmissionError::ContainedByWithoutJoinLevel`] when
/// `contained_by` is set, `join_level` is not and the operation is no
/// Subscription.
const fn admit_contained_by(operation: LinkedOperation, contained_by: Option<&[Identifier]>, join_level: Option<NonZeroU32>) -> Result<(), AdmissionError> {
    match (operation, contained_by, join_level) {
        (LinkedOperation::Subscription, _, _) | (_, None, _) | (_, Some(_), Some(_)) => Ok(()),
        (
            LinkedOperation::RetrieveEntity
            | LinkedOperation::QueryEntities
            | LinkedOperation::EntityMapQuery
            | LinkedOperation::PurgeEntities
            | LinkedOperation::QueryRegistrations
            | LinkedOperation::TemporalDeleteByQuery
            | LinkedOperation::RetrieveTemporal(_)
            | LinkedOperation::QueryTemporal(_)
            | LinkedOperation::EntityMapTemporalQuery(_),
            Some(_),
            None,
        ) => Err(AdmissionError::ContainedByWithoutJoinLevel),
    }
}

/// The Core rule: a reaching member needs a retrieving join that walks at
/// least as deep as it reaches (clauses 5.7.1.4, 5.7.2.4).
fn within_join(member: ReachingMember, depth: NonZeroU32, join: Option<JoinMode>, join_level: Option<NonZeroU32>) -> Result<(), AdmissionError> {
    if LinkedReference::of_join(join).is_none() {
        return Err(AdmissionError::WithoutJoin(member));
    }
    let join_level = traversal_depth(join_level);
    if depth > join_level {
        return Err(AdmissionError::DeeperThanJoinLevel { member, depth, join_level });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
