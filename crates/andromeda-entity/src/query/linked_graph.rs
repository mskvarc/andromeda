//! The Linked Entities a join reaches from the entities of an answer or a
//! notification (clause 4.5.23).
//!
//! The traversal is the Linked Entity engine's. What is decided here is which of its
//! two readings runs: over whole Entities, or over split ones that are assembled
//! first (clause 4.3.6.7). Where no context source is asked, because the read is
//! limited to this broker or the tenant holds no registration, the parts held here are
//! the whole.

use crate::{
    error::EntityError,
    query::{EntityQueryService, core_linked_source::CoreLinkedSource, reached_entities::ReachedEntities, split_linked_source::AssemblingLinkedSource},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{
    graph::{LinkedGraph, RootEdges},
    holding::{LinkedHolding, LinkedScope},
    join::TraversalBounds,
    split_traversal::traverse_split,
    traversal::traverse,
};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;

/// How the Linked Entities of one join are read and written.
#[derive(Clone, Copy)]
pub struct LinkedReading<'r> {
    /// The branch they are read from.
    pub target: &'r ContextTarget,
    /// Who holds them, as the operation says.
    pub holding: LinkedHolding,
    /// Whether they carry their clause 4.8 system times.
    pub sys_attrs: SysAttrsInclusion,
    /// The context they are compacted under, which is that of the roots.
    pub context: &'r ContextSpec,
    /// Those the holders of the roots nested under the Relationships of these, read
    /// into the model. Each is as its one holder has it.
    pub carried: &'r [ReceivedState],
}

impl LinkedReading<'_> {
    /// Who holds them in the branch they are read from. A Snapshot is limited to the
    /// local scope whatever the operation says (clause 5.5.15).
    pub(crate) const fn holding_in_branch(&self) -> LinkedHolding {
        if self.target.permits_federation() {
            self.holding
        } else {
            LinkedHolding::Local
        }
    }
}

impl EntityQueryService {
    /// Who holds the Linked Entities of a join for a request or a Subscription that
    /// considers the holders `scope` says.
    #[must_use]
    pub fn linked_holding(&self, scope: LinkedScope) -> LinkedHolding {
        match scope {
            LinkedScope::Local => LinkedHolding::Local,
            LinkedScope::Distributed { split_entities } => self
                .remote_linked
                .as_ref()
                .map_or(LinkedHolding::Whole, |remote| remote.split_entities(split_entities).into()),
        }
    }

    /// Follow the edges of `roots` to every Linked Entity within `bounds`, read as
    /// `reading` says.
    ///
    /// `reached` is what the `q` of the same answer assembled of split Entities, if it
    /// followed a hop. The join takes them from there and asks no source for them
    /// again.
    ///
    /// # Errors
    ///
    /// Returns the store's [`EntityError`] when a level cannot be read.
    pub async fn linked_graph(
        &self,
        roots: RootEdges,
        bounds: &TraversalBounds,
        reading: LinkedReading<'_>,
        reached: Option<ReachedEntities>,
    ) -> Result<LinkedGraph<Entity>, EntityError> {
        // Boxed: every read and notification that may join would carry the traversal inline.
        match reading.holding_in_branch() {
            LinkedHolding::Split if self.consults_sources(reading.target) => {
                Box::pin(traverse_split(&mut AssemblingLinkedSource::new(self, reading, reached), roots, bounds)).await
            }
            LinkedHolding::Split | LinkedHolding::Whole | LinkedHolding::Local => {
                Box::pin(traverse(&CoreLinkedSource::new(self, reading), roots, bounds)).await
            }
        }
    }
}
