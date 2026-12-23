//! Grouping again the entities only this broker holds a part of, whose value
//! keys a source holds (temporal aggregation grouping extension).
//!
//! The store groups what it reads by the keys it holds, and pages it: a page
//! ends on the boundary of a period, which the range of the response names and
//! the next page opens at (clause 6.3.10). A key held elsewhere changes the
//! groups of a period and never which periods a page holds, so such an entity
//! is aggregated again over the periods of its page alone, and counts the
//! groups of that page against the bound on them.
//!
//! A part the store refused to aggregate on its own was read on no page. The
//! keys may tell apart the instances it could not combine, so it is judged
//! again over the whole window, as the store judged it, and then cut where the
//! page of the others ends.

use crate::temporal::{
    ProblemResponse,
    query::{
        hub_aggregation::render_merged_instances,
        in_effect_gathering::GatheringRequest,
        key_instances::GatheredKeys,
        local_parts::LocalParts,
        whole_range_join::close_hub_aggregates,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::MergeMode, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    instance_narrowing::InstanceNarrowing,
    merged_parts::EntityParts,
    query_reading::QueryReading,
    service::{TemporalRange, TemporalService},
};
use axum::http::Uri;
use chrono::{DateTime, Utc};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    mem,
};

/// Group again, by the instances `keys` holds, every entity of `local` a source
/// holds a key instance of and no part, as `merged` says, and answer the clause
/// 6.3.17 warnings of the ones that could not be.
///
/// # Errors
///
/// The failures of [`KeyedRendering::render`].
pub(super) async fn regroup_local_parts(
    service: &TemporalService,
    request: GatheringRequest<'_>,
    local: &mut LocalParts,
    keys: &mut GatheredKeys,
    merged: impl Fn(&Identifier) -> bool,
) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
    // clone: the set outlives the refused parts it is read from
    let held: HashSet<Identifier> = local.held().cloned().collect();
    // clone: the list outlives the key instances taken of each entity
    let mut keyed: Vec<Identifier> = keys
        .keyed()
        .filter(|entity_id| held.contains(*entity_id) && !merged(entity_id))
        .cloned()
        .collect();
    if keyed.is_empty() {
        return Ok(Vec::new());
    }
    keyed.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    let refused: HashSet<Identifier> = local
        .refused
        .extract_if(.., |part| keyed.contains(&part.entity_id))
        .map(|part| part.entity_id)
        .collect();
    let (unread, on_the_page) = keyed
        .into_iter()
        .map(|entity_id| keys.parts_of(entity_id, Vec::new(), &held))
        .partition(|part| refused.contains(&part.entity_id));
    let GatheringRequest { target, query } = request;
    let rendering = KeyedRendering {
        service,
        target,
        params: query.params,
        reading: QueryReading {
            context: query.context,
            language_targeting: query.language_targeting,
        },
        range: local.range,
        instance: query.instance,
    };
    let (mut regrouped, warnings) = rendering.render(on_the_page, unread).await?;
    close_hub_aggregates(query.params, &mut local.entities, &mut regrouped);
    put_in_place(&mut local.entities, regrouped);
    Ok(warnings)
}

/// Put each of `regrouped` in the place of the entity the store grouped, and
/// the ones it refused among the others, in the default order of clause 4.23.
fn put_in_place(entities: &mut Vec<TemporalHistory>, regrouped: Vec<TemporalHistory>) {
    // clone: the positions are read while the entities are replaced
    let positions: HashMap<Identifier, usize> = entities
        .iter()
        .enumerate()
        .filter_map(|(position, entity)| Some((entity.id().cloned()?, position)))
        .collect();
    for entity in regrouped {
        let held = entity
            .id()
            .and_then(|entity_id| positions.get(entity_id))
            .and_then(|position| entities.get_mut(*position));
        match held {
            Some(held) => with_streams_past_the_page(held, entity),
            None => entities.push(entity),
        }
    }
    entities.sort_by(|left, right| left.id().map(Identifier::as_str).cmp(&right.id().map(Identifier::as_str)));
}

/// Put `regrouped` in the place of `held`, the same entity as the store grouped
/// it, with the streams that have no period on the page and so no group to be
/// put in: the store names them all the same.
pub(crate) fn with_streams_past_the_page(held: &mut TemporalHistory, regrouped: TemporalHistory) {
    let grouped_by_the_store = mem::replace(held, regrouped);
    match (held, grouped_by_the_store) {
        (TemporalHistory::Aggregates(regrouped), TemporalHistory::Aggregates(grouped_by_the_store)) => {
            regrouped.merge(grouped_by_the_store, MergeMode::Inclusive);
        }
        (TemporalHistory::Aggregates(_) | TemporalHistory::Instances(_), TemporalHistory::Aggregates(_) | TemporalHistory::Instances(_)) => {}
    }
}

/// How the parts held here alone are aggregated again.
#[derive(Clone, Copy)]
pub(crate) struct KeyedRendering<'r> {
    /// The service the parts are read and aggregated in.
    pub(crate) service: &'r TemporalService,
    /// The branch the request reads.
    pub(crate) target: &'r ContextTarget,
    /// The request.
    pub(crate) params: &'r AdmittedTemporalRequest,
    /// How the request's text is read.
    pub(crate) reading: QueryReading<'r>,
    /// The range of the page the local read answered, when that stops short of
    /// the window.
    pub(crate) range: Option<TemporalRange>,
    /// The request URI a failure names.
    pub(crate) instance: &'r Uri,
}

impl KeyedRendering<'_> {
    /// Aggregate the parts `on_the_page` over the periods of the page, and the
    /// `unread` ones, which the local read refused, over the whole window and
    /// cut at the end of the page.
    ///
    /// # Errors
    ///
    /// The failures of [`render_merged_instances`].
    pub(crate) async fn render(
        self,
        on_the_page: Vec<EntityParts>,
        unread: Vec<EntityParts>,
    ) -> Result<(Vec<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        let page_end = self.range.and_then(page_end);
        let mut entities = Vec::new();
        let mut warnings = Vec::new();
        if !on_the_page.is_empty() {
            let params = self.params_of_the_page(page_end);
            let (rendered, unreadable) = self.rendered(&params, on_the_page).await?;
            entities.extend(rendered);
            warnings.extend(unreadable);
        }
        if !unread.is_empty() {
            let (mut rendered, unreadable) = self.rendered(self.params, unread).await?;
            if let Some(page_end) = page_end {
                let timeproperty = self.params.timeproperty_or_default();
                for entity in &mut rendered {
                    entity.retain_instants(timeproperty, |instant| instant <= page_end);
                }
            }
            entities.extend(rendered);
            warnings.extend(unreadable);
        }
        Ok((entities, warnings))
    }

    /// The request over the part of its window a page ending at `page_end`
    /// holds.
    fn params_of_the_page(&self, page_end: Option<DateTime<Utc>>) -> Cow<'_, AdmittedTemporalRequest> {
        let interval = self.range.and_then(|range| range.interval.preceding(page_end?));
        interval.map_or(Cow::Borrowed(self.params), |interval| {
            // clone: the response is still ranged over the window the client asked for
            let mut params = self.params.clone();
            params.set_interval(interval);
            Cow::Owned(params)
        })
    }

    /// `parts` aggregated under `params`.
    async fn rendered(&self, params: &AdmittedTemporalRequest, parts: Vec<EntityParts>) -> Result<(Vec<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        render_merged_instances(
            self.service,
            self.target,
            params,
            self.reading,
            parts,
            InstanceNarrowing::ByEachHolder,
            self.instance,
        )
        .await
    }
}

/// The boundary the page of `range` ends on, at which the next one opens;
/// `None` when nothing of the window remains. A grouped aggregate takes no
/// `lastN`, so its pages run forwards.
fn page_end(range: TemporalRange) -> Option<DateTime<Utc>> {
    match range.direction {
        PageDirection::Forward => range.next.and_then(|next| next.interval.opening().copied()),
        PageDirection::Backward { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::query::keyed_local_parts::{page_end, put_in_place},
        test_history::held_aggregates,
    };
    use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::temporal::{
        continuation::{PageEdge, TemporalContinuation},
        instance_page::PageDirection,
        window::TimeInterval,
    };
    use andromeda_temporal::service::TemporalRange;
    use chrono::{DateTime, Utc};
    use sonic_rs::json;

    fn at(hour: u32) -> DateTime<Utc> {
        format!("2026-11-06T{hour:02}:00:00Z").parse().expect("a valid instant")
    }

    /// The average speed of the truck `number` under `zone`, and each attribute
    /// of `past_the_page`, no period of which is on the page.
    fn truck(number: u32, zone: &str, past_the_page: &[&str]) -> TemporalHistory {
        let speed = json!({"type": "Property", "avg": {zone: [[10, "2026-11-06T00:00:00Z", "2026-11-06T01:00:00Z"]]}});
        let mut entity = json!({"id": format!("urn:ngsi-ld:Truck:{number}"), "type": "Truck", "speed": speed});
        for attribute in past_the_page {
            entity[*attribute] = json!({"type": "Property", "avg": {"@none": []}});
        }
        held_aggregates(&entity)
    }

    fn aggregates(histories: &[TemporalHistory]) -> Vec<&AggregatedTemporalEntity> {
        histories
            .iter()
            .filter_map(|history| match history {
                TemporalHistory::Aggregates(entity) => Some(entity),
                TemporalHistory::Instances(_) => None,
            })
            .collect()
    }

    /// Clause 6.3.10: a page ends on the boundary the next one opens at, and a
    /// page nothing of the window remains past has none.
    #[test]
    fn a_page_ends_where_the_next_one_opens() {
        let interval = TimeInterval::Between { from: at(0), to: at(12) };
        for (boundary, end) in [(at(10), Some(at(10))), (at(12), None)] {
            let range = TemporalRange {
                interval,
                observed: Some((at(0), at(9))),
                direction: PageDirection::Forward,
                next: TemporalContinuation::following(interval, PageDirection::Forward, PageEdge::PeriodBoundary { boundary }, None),
            };
            pretty_assertions::assert_eq!(page_end(range), end);
        }
    }

    /// An entity grouped again takes the place of the one the store grouped and
    /// keeps the attribute no period of which is on the page; one the store
    /// refused joins the others in the order of their identifiers.
    #[test]
    fn an_entity_grouped_again_stands_where_the_store_had_it() {
        let mut entities = vec![truck(1, "@none", &["load"]), truck(3, "@none", &[])];
        put_in_place(&mut entities, vec![truck(1, "north", &[]), truck(2, "south", &[])]);
        let expected = [truck(1, "north", &["load"]), truck(2, "south", &[]), truck(3, "@none", &[])];
        pretty_assertions::assert_eq!(aggregates(&entities), aggregates(&expected));
    }
}
