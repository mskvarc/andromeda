//! The list a read request narrows its entities by, expanded once.
//!
//! A query has its list compiled already: `EntityQueryService` caches a
//! compiled query keyed on the parameters and the context fingerprint, and the
//! list is taken off it, so the handlers never expand the same `pick`, `omit`
//! or `attrs` terms a second time. A query that named none of the three has
//! nothing to narrow, and compiling it for that would be pure waste. A
//! retrieval compiles no query, so its terms are expanded here.

use andromeda_entity::{
    error::EntityError,
    query::{EntityQueryService, answer_list::AnswerList},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::narrowing::list::ListInForce;
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetFilter,
    projection::{expanded_projection::ExpandedProjection, projected_members::ProjectedMembers},
};
use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::admitted::AdmittedEntityQuery};
use iri_rs::IriBuf;

/// The expanded list of one read request, held so the borrows handed to the
/// renderer and the join outlive it. The default names nothing and selects
/// every member.
#[derive(Default)]
pub(crate) struct RequestProjection {
    /// The clause 4.21 projection, empty when the request named neither `pick`
    /// nor `omit`.
    projection: ExpandedProjection,
    /// The `attrs` names, empty when the request named none.
    attrs: Vec<IriBuf>,
    /// What an entity has to carry for the projection to leave it a member.
    members: ProjectedMembers,
    /// The datasets the instances of those members are read in.
    member_datasets: DatasetFilter,
}

impl RequestProjection {
    /// The list of a query, or the default when it names none.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError`] when the query cannot be compiled against the
    /// active context.
    pub(crate) async fn of_query(service: &EntityQueryService, params: &AdmittedEntityQuery, context: &ContextSpec) -> Result<RequestProjection, EntityError> {
        if params.pick.is_none() && params.omit.is_none() && params.attrs.is_none() {
            return Ok(RequestProjection::default());
        }
        let compiled = service.compile_query_public(params, context, service.language_targeting()).await?;
        Ok(RequestProjection {
            projection: compiled.projection,
            attrs: compiled.selection.attrs,
            members: compiled.selection.projected_members,
            member_datasets: compiled.selection.member_datasets,
        })
    }

    /// The list of a single-entity retrieval.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError`] when a term cannot be expanded against the
    /// active context, or names a member its parameter does not admit.
    pub(crate) async fn of_retrieval(service: &EntityQueryService, params: &GetEntityParams, context: &ContextSpec) -> Result<RequestProjection, EntityError> {
        let projection = service
            .compile_projection(params.pick.as_deref(), params.omit.as_deref(), context)
            .await?
            .unwrap_or_default();
        let attrs = service.expand_attribute_names(params.attrs.as_deref().unwrap_or_default(), context).await?;
        Ok(RequestProjection {
            members: ProjectedMembers::of(&projection),
            projection,
            attrs,
            member_datasets: DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default()),
        })
    }

    /// The clause 4.21 projection, or `None` when the request named neither
    /// `pick` nor `omit`.
    pub(crate) fn projection(&self) -> Option<&ExpandedProjection> {
        Some(&self.projection).filter(|projection| !projection.is_empty())
    }

    /// The list the request narrows every entity of the payload by, Linked
    /// Entities included (clauses 5.7.1.5 and 5.7.2.5).
    pub(crate) fn list(&self) -> ListInForce<'_> {
        ListInForce::of(Some(&self.projection), &self.attrs)
    }

    /// The list the request answers its entities by, with what an entity has
    /// to carry to be answered under it (clauses 5.7.1.4, 5.7.1.5, 5.7.2.4 and
    /// 5.7.2.5).
    pub(crate) const fn answer_list(&self) -> AnswerList<'_> {
        AnswerList::new(&self.projection, self.attrs.as_slice(), &self.members, &self.member_datasets)
    }
}
