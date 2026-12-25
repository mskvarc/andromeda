//! The hops of a `q` that left types out of their listing, for the join of the same answer
//! (clauses 4.3.6.2, 4.5.23.1 and 5.12).
//!
//! The types of an Entity are the ones it is stored with and every `objectType` a
//! Relationship crossed by the `q` or the join declares of it. A hop lists what its
//! Relationship names a page at a time, and the pages after the first leave out what no
//! source can be asked for by the types a page showed. Where an auxiliary source is
//! registered for such a type it can't be asked for an Entity that doesn't exist. It can
//! once the join reaches the Entity through another Relationship and by a type a source
//! holds it of, so the join has these hops say what they declare it of.

use crate::{
    error::EntityError,
    port::linked_target::LinkedTarget,
    query::{EntityQueryService, covered_targets::StoredQuery, reached_entities::ReachedEntities, split_listing::ListedChain},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    filter::reading::source_held_targets::{SourceHeldTargets, TargetHolders},
};

/// The hops of one query that left out types which lead to auxiliary sources.
#[derive(Debug)]
pub(crate) struct PartlyListedHops {
    /// The query.
    compiled: CompiledEntityQuery,
    /// The hops, at least one.
    hops: Vec<PartlyListedHop>,
}

/// One such hop.
#[derive(Debug)]
pub(crate) struct PartlyListedHop {
    /// The Relationships crossed to reach what it names.
    pub(crate) chain: Vec<AttributeIri>,
    /// For each Relationship before the last, the entities it names that the next is not
    /// read on: they were followed from the whole of them, by every type.
    pub(crate) passed_over: Vec<Option<SourceHeldTargets>>,
}

impl PartlyListedHops {
    /// The `hops` of `compiled`, `None` for none.
    pub(crate) fn of(compiled: &CompiledEntityQuery, hops: Vec<PartlyListedHop>) -> Option<PartlyListedHops> {
        // clone: the join reads the query past the request's own hold on it
        (!hops.is_empty()).then(|| PartlyListedHops {
            compiled: compiled.clone(),
            hops,
        })
    }
}

impl EntityQueryService {
    /// Those of `targets`, entities of the branch `target`, that a hop of the filter
    /// `reached` comes from names and may have left out, each by the types the hop
    /// declares it of, by one statement for each hop. A hop lists what is stored here by
    /// every type an auxiliary source is registered for it by, so of these none is left out.
    ///
    /// # Errors
    ///
    /// As [`EntityQueryService::identified_targets`].
    pub(crate) async fn left_out_of_the_filter(
        &self,
        target: &ContextTarget,
        targets: &[LinkedTarget],
        reached: &ReachedEntities,
    ) -> Result<Vec<LinkedTarget>, EntityError> {
        let Some(PartlyListedHops { compiled, hops }) = reached.partly_listed() else {
            return Ok(Vec::new());
        };
        let unheld = targets.iter().filter(|target| target.holders == TargetHolders::Sources);
        let unheld: Vec<Identifier> = unheld.map(|target| target.id.clone()).collect(); // clone: the listing names them as a list
        let mut left_out = Vec::new();
        if unheld.is_empty() {
            return Ok(left_out);
        }
        for PartlyListedHop { chain, passed_over } in hops {
            let chain: Vec<&AttributeIri> = chain.iter().collect();
            let passed_over: Vec<Option<&SourceHeldTargets>> = passed_over.iter().map(Option::as_ref).collect();
            let listed = ListedChain {
                chain: &chain,
                passed_over: &passed_over,
            };
            let query = StoredQuery { target, compiled };
            left_out.extend(self.identified_targets(query, listed, &unheld).await?);
        }
        Ok(left_out)
    }
}
