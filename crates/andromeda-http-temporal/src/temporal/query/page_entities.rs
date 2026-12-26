//! Which entities the page of an aggregated query holds, before the ones this broker aggregates are aggregated (clauses 5.5.9 and 5.7.4.4).
//!
//! The page is cut from the merged entities by their identifiers, which the first answers of the sources name. Only the entities on it need their instances gathered, however many a source holds.
//!
//! An entity on it that turns out to have nothing to answer keeps its place until the page is cut: the ones after it are on the next page, where they are aggregated.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    query::{forwarding::ForwardedHistory, local_parts::LocalParts},
};
use andromeda_federation::{
    split_entities::SplitEntities,
    temporal_result::{SourceNarrowing, joining_entities},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    page_window::PageWindow,
    projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
};
use andromeda_temporal::error::TemporalError;
use axum::http::Uri;
use indexmap::IndexMap;
use std::collections::HashSet;

/// The page of a query, and what decides which entities are on it.
#[derive(Clone, Copy)]
pub(super) struct PageSelection<'r> {
    /// The window of the page, `None` where the store read it.
    pub(super) window: Option<&'r PageWindow>,
    /// The query, asked under `filtering`.
    pub(super) params: &'r TemporalQueryParameters,
    /// Whether an entity's attributes may be spread over several sources.
    pub(super) filtering: SplitEntities,
    /// The members the query keeps.
    pub(super) projection: &'r ExpandedProjection,
    /// The entities the `attrs` list selects, when the query has one.
    pub(super) selected: &'r HashSet<Identifier>,
}

impl PageSelection<'_> {
    /// The entities on the page, of those `local` holds and the ones `history`
    /// names; `None` where a later step may leave one out, which the page then
    /// closes up over: a projection without the identifier and the type leaves out
    /// an entity whose aggregates it keeps none of.
    ///
    /// # Errors
    ///
    /// The classified failure of a window that doesn't read back, which validation
    /// has already ruled out.
    pub(super) fn entities(self, local: &LocalParts, history: &ForwardedHistory, instance: &Uri) -> Result<Option<HashSet<Identifier>>, ProblemResponse> {
        let stands = self.projection.keeps(&ExpandedProjectionTerm::Id) || self.projection.keeps(&ExpandedProjectionTerm::Type);
        let Some(window) = self.window.filter(|_| stands) else {
            return Ok(None);
        };
        let narrowing = SourceNarrowing::of(self.params, self.filtering)
            .map_err(TemporalError::from)
            .with_instance(instance)?;
        let listed = self.params.attrs.as_deref().is_some_and(|names| !names.is_empty());
        let merged: HashSet<&Identifier> = local
            .held()
            .chain(history.sources.iter().flat_map(|answer| joining_entities(answer, narrowing)))
            .filter(|entity_id| !listed || self.selected.contains(*entity_id))
            .collect();
        let mut merged: Vec<&Identifier> = merged.into_iter().collect();
        merged.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        // clone: the page outlives the answers, which the merge takes
        Ok(Some(window.cut(merged, |entity_id| entity_id.as_str()).into_iter().cloned().collect()))
    }
}

/// The entity `entity_id` without a member, which holds its place in a merge a page is cut from.
pub(super) fn stand_in(entity_id: Identifier) -> TemporalHistory {
    TemporalHistory::Aggregates(AggregatedTemporalEntity {
        id: entity_id,
        type_: EntityTypeValue::Multiple(Vec::new()),
        attrs: IndexMap::new(),
    })
}

/// Put a stand-in into `merged` for each entity of `page` it doesn't hold, and answer which those are.
pub(super) fn stand_in_for_missing(page: &HashSet<Identifier>, merged: &mut Vec<TemporalHistory>) -> HashSet<Identifier> {
    let held: HashSet<&Identifier> = merged.iter().filter_map(TemporalHistory::id).collect();
    // clone: the set outlives the page, and the stand-ins own their identifiers
    let missing: HashSet<Identifier> = page.iter().filter(|entity_id| !held.contains(entity_id)).cloned().collect();
    merged.extend(missing.iter().cloned().map(stand_in));
    missing
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            TemporalQueryParameters,
            query::{
                forwarding::ForwardedHistory,
                local_parts::LocalParts,
                page_entities::{PageSelection, stand_in_for_missing},
            },
        },
        test_history::held_aggregates,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::{
        page_window::PageWindow,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
    };
    use axum::http::Uri;
    use pct::form;
    use sonic_rs::json;
    use std::collections::HashSet;

    fn room(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Room:{number}").parse().expect("a valid identifier")
    }

    /// Room `number` with an aggregate, or bare.
    fn held(number: u32, aggregated: bool) -> TemporalHistory {
        let mut entity = json!({"id": room(number).to_string(), "type": "Room"});
        if aggregated {
            entity["level"] = json!({"type": "Property", "totalCount": [[1, "2026-11-06T08:00:00Z", "2026-11-06T09:00:00Z"]]});
        }
        held_aggregates(&entity)
    }

    /// Rooms 1 and 4 are held here and 2, 4 and 5 at a source, which names Room 3
    /// without data in an answer that is whole: it holds none of the window.
    #[test]
    fn the_page_is_cut_from_the_entities_that_join() {
        let local = LocalParts::new(vec![held(1, true), held(4, true)], Vec::new(), Vec::new(), None);
        let history = ForwardedHistory::answered_by(vec![ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities: vec![held(5, true), held(3, false), held(4, true), held(2, true)],
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }]);
        let instance = Uri::from_static("/ngsi-ld/v1/temporal/entities");
        let window = PageWindow::offset(2, 1);
        let whole = ExpandedProjection::default();
        let without_id = ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Scope]).build();
        let of = |query: &str| -> TemporalQueryParameters { form::from_str(query).expect("a valid temporal query") };
        let selected = HashSet::from([room(4), room(5)]);
        for (query, projection, page) in [
            ("format=aggregatedValues&timerel=after&timeAt=2026-11-06T00:00:00Z", &whole, Some(vec![2, 4])),
            (
                "format=aggregatedValues&timerel=after&timeAt=2026-11-06T00:00:00Z&attrs=level",
                &whole,
                Some(vec![5]),
            ),
            ("format=aggregatedValues&timerel=after&timeAt=2026-11-06T00:00:00Z", &without_id, None),
        ] {
            let selection = PageSelection {
                window: Some(&window),
                params: &of(query),
                filtering: SplitEntities::Complete,
                projection,
                selected: &selected,
            };
            let Ok(entities) = selection.entities(&local, &history, &instance) else {
                panic!("the window reads back");
            };
            let page = page.map(|numbers| numbers.into_iter().map(room).collect::<HashSet<_>>());
            pretty_assertions::assert_eq!(entities, page, "{query}");
        }
    }

    /// An entity of the page that could not be aggregated leaves its place empty, so
    /// the page doesn't take one that was not aggregated for it from the next.
    #[test]
    fn a_missing_entity_of_the_page_keeps_its_place() {
        let mut merged = vec![held(1, true), held(3, true)];
        let missing = stand_in_for_missing(&HashSet::from([room(1), room(2)]), &mut merged);
        pretty_assertions::assert_eq!(missing, HashSet::from([room(2)]));
        let mut ids: Vec<&Identifier> = merged.iter().filter_map(TemporalHistory::id).collect();
        ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        pretty_assertions::assert_eq!(ids, vec![&room(1), &room(2), &room(3)]);
    }
}
