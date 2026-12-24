//! What a retrieval under `lastN` leaves to its next page (clauses 5.7.3.4 and 6.3.10).
//!
//! `lastN` counts the instances of each Attribute, over the parts of every holder, so
//! the next page owes each the ones this one didn't serve of it. An Attribute that has
//! had its `lastN` is asked for no more, however long its history: the page would end
//! where a source stops in it. The instances past the page are known here where a
//! holder answered them. A source that stops short says how far its answer reaches, and
//! may name an Attribute without an instance whose instances all lie past that, as the
//! page does with what it owes. It need not name every such Attribute, so it is asked
//! for the latest instance of each there.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    collect_temporal_warnings,
    complete_history::HistoryCompleteness,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::{AssembledHistory, RetrievalRound},
};
use andromeda_federation::{
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    outcome::ForwardedTemporalEntities,
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection::ExpandedProjection,
    temporal::{
        owed_instances::{CountedInstances, OwedAttribute, OwedInstances},
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_temporal::{error::TemporalError, owed_names::ServedInstances, service::TemporalRange};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    mem,
    num::NonZeroU32,
    slice,
};

/// What is known of the history past a page before any source is asked for it.
pub(super) struct PastThePage {
    /// The registrations whose source stopped short of the window at an instant it names.
    stopping: Vec<Identifier>,
    /// The Attributes these sources name without an instance.
    named: HashSet<AttributeName>,
    /// What the page of the part held here leaves owed of it.
    held_here: Option<OwedInstances>,
}

impl PastThePage {
    /// What `answers`, those of the sources, and `held_here`, the part held here, say of it.
    pub(super) fn of(answers: &[ForwardedTemporalEntities], held_here: Option<OwedInstances>) -> PastThePage {
        let mut past = PastThePage {
            stopping: Vec::new(),
            named: HashSet::new(),
            held_here,
        };
        for answer in answers.iter().filter(|answer| answer.says_where_it_stops()) {
            // clone: the sources and the names are read once the merge took the answers
            past.stopping.extend(answer.registration_id.clone());
            let emptied = answer
                .entities
                .iter()
                .filter_map(TemporalHistory::instances)
                .flat_map(|document| document.emptied().keys());
            past.named.extend(emptied.filter(|name| !name.is_scope()).cloned());
        }
        past
    }
}

/// The page a retrieval is answered on.
pub(super) struct AnsweredPage {
    /// The history the page holds.
    pub(super) history: TemporalHistory,
    /// Its range and the request that continues it, when it stops short of the window.
    pub(super) range: Option<TemporalRange>,
    /// What the pages after it owe each Attribute of a `lastN`, when that is known.
    pub(super) owed: Option<OwedInstances>,
    /// The clause 6.3.17 warnings of settling it.
    pub(super) warnings: Vec<NgsiLdWarning>,
}

/// What the pages after this one owe, and what finding it out has to say.
pub(super) struct LeftOwed {
    /// The Attributes that hold more and are owed some of it, `None` when there is none, when it isn't known, or on a page read forwards.
    pub(super) owed: Option<OwedInstances>,
    /// The clause 6.3.17 warnings.
    pub(super) warnings: Vec<NgsiLdWarning>,
}

impl RetrievalRound<'_> {
    /// Keep of `history`, merged of the parts of several holders, the instances its page is asked for: the last `lastN` of each Attribute, or as many as the pages before left it owed.
    pub(super) fn keep_last_n(self, history: &mut TemporalHistory) {
        let timeproperty = self.params.timeproperty_or_default();
        match (self.params.last_n, &self.params.page_last_n) {
            (Some(_), Some(owed)) => history.keep_most_recent(timeproperty, |name| usize::try_from(owed.of_every_dataset(name)).unwrap_or(usize::MAX)),
            (Some(last_n), None) => history.keep_last(timeproperty, last_n),
            (None, _) => {}
        }
    }

    /// The page of `history`, the answer `assembled` of the parts and reduced to `projection`: ended where a contributor stopped short, its aggregates of the whole range closed to one period. The sources of `failing` are asked for nothing more.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::serve_page`], and the failures of [`RetrievalRound::close_to_one_period`].
    pub(super) async fn answered_page(
        self,
        mut history: TemporalHistory,
        assembled: AssembledHistory,
        past: PastThePage,
        projection: &ExpandedProjection,
        failing: &[Identifier],
    ) -> Result<AnsweredPage, ProblemResponse> {
        let AssembledHistory {
            mut completeness,
            cut,
            computed_there,
            ..
        } = assembled;
        let window = self.params.window().map_err(TemporalError::from).with_instance(self.instance)?;
        let LeftOwed { owed, mut warnings } = self.serve_page(&mut completeness, &mut history, past, projection).await?;
        let closing = self.close_to_one_period(&computed_there, (window.interval, cut.as_ref()), failing, slice::from_mut(&mut history));
        warnings.extend(Box::pin(closing).await?);
        let range = completeness.range(slice::from_ref(&history), window.timeproperty);
        Ok(AnsweredPage {
            history,
            range,
            owed,
            warnings,
        })
    }

    /// End `history`, the answer reduced to `projection`, where `completeness` does, and settle what the pages after it owe each Attribute.
    ///
    /// # Errors
    ///
    /// The classified failure of a forwarding this broker's own store failed, and of expanding a name.
    async fn serve_page(
        self,
        completeness: &mut HistoryCompleteness,
        history: &mut TemporalHistory,
        past: PastThePage,
        projection: &ExpandedProjection,
    ) -> Result<LeftOwed, ProblemResponse> {
        let timeproperty = self.params.timeproperty_or_default();
        let page = slice::from_mut(history);
        let mut warnings = completeness.settle(page, timeproperty);
        let (Some(last_n), Some(bound)) = (self.params.last_n, completeness.bound_of_last_n()) else {
            completeness.cut(page, timeproperty);
            let owed = match completeness {
                HistoryCompleteness::Local(_) => past.held_here,
                HistoryCompleteness::Complete | HistoryCompleteness::UpTo(_) => None,
            };
            return Ok(LeftOwed { owed, warnings });
        };
        let mut served = HashMap::new();
        for history in page.iter() {
            let counted = self
                .service
                .served_instances(history, timeproperty, |instant| bound.admits(instant), self.request.context);
            served.extend(counted.await.with_instance(self.instance)?);
        }
        let served = served;
        let interval = bound.interval;
        completeness.cut(page, timeproperty);
        let edge = completeness.bound_of_last_n().map(|bound| bound.served_span(page, timeproperty).0);
        let Some(rest) = edge.and_then(|edge| interval.preceding(edge)) else {
            return Ok(LeftOwed { owed: None, warnings });
        };
        let (latest, asking) = self.latest_in(rest, &past.stopping, projection).await?;
        warnings.extend(asking);
        let past_there = latest.as_ref().map(|latest| {
            let rest = TemporalWindow::builder().interval(rest).timeproperty(timeproperty).build();
            attributes_within(rest, latest)
        });
        let here = served.iter().filter(|(_, served)| served.past).map(|(name, _)| name);
        let held_here = past.held_here.iter().flat_map(OwedInstances::attributes);
        // The page names only what the projection leaves of the answers.
        let named = past.named.iter().filter(|name| served.contains_key(*name));
        let past = past_there
            .as_ref()
            .map(|there| there.iter().chain(here).chain(held_here).chain(named).collect());
        let owed = match LeftToServe::of(last_n, self.params.page_last_n.as_ref(), &served, past) {
            LeftToServe::Nothing => {
                completeness.owe(None);
                None
            }
            LeftToServe::Some(owed) => {
                for page in page.iter_mut() {
                    name_owed(page, latest.iter().flatten(), &owed);
                }
                completeness.owe(Some(owed.most()));
                Some(owed)
            }
            LeftToServe::Unknown => {
                completeness.owe(Some(last_n));
                None
            }
        };
        Ok(LeftOwed { owed, warnings })
    }

    /// The latest instance in `rest` of each Attribute `projection` leaves of the part the sources of `stopping` hold, with the clause 6.3.17 warnings of asking for them. `None` where a source gives no answer, which may hold any Attribute there. A source may answer more than the rest it is asked for.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::serve_page`].
    async fn latest_in(
        self,
        rest: TimeInterval,
        stopping: &[Identifier],
        projection: &ExpandedProjection,
    ) -> Result<(Option<Vec<TemporalHistory>>, Vec<NgsiLdWarning>), ProblemResponse> {
        if stopping.is_empty() {
            return Ok((Some(Vec::new()), Vec::new()));
        }
        let mut latest = self.params.latest_in_window();
        latest.set_interval(rest);
        let latest = latest;
        let request = ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params: &latest,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Among(stopping),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        };
        let answered = self
            .forwarding
            .forward_temporal_retrieve(self.target, request, RefusedAggregate::Reported)
            .await
            .map_err(QueryForwardingError::Federation);
        let answered = forwarding_outcome(answered, self.instance)?;
        let warnings = collect_temporal_warnings(&answered.results);
        if !answered.sources.failing.is_empty() || !answered.sources.refusing.is_empty() {
            return Ok((None, warnings));
        }
        let mut latest: Vec<TemporalHistory> = answered.results.into_iter().flat_map(|answer| answer.entities).collect();
        self.service
            .project_histories(&mut latest, projection, self.request.context)
            .await
            .with_instance(self.instance)?;
        Ok((Some(latest), warnings))
    }
}

/// What a page leaves to the ones after it.
#[derive(Debug, PartialEq, Eq)]
enum LeftToServe {
    /// Every Attribute has had what it is entitled to or holds nothing more.
    Nothing,
    /// Of these Attributes, some instances each.
    Some(OwedInstances),
    /// Which Attributes hold more isn't known, so each is owed the whole `lastN` again.
    Unknown,
}

impl LeftToServe {
    /// What the page of a `lastN` that serves `served` leaves, `before` being what the pages before it left owed and `past` the Attributes that hold more, when that is known. An aggregate that doesn't say how many instances it is of leaves its Attribute all it was owed.
    fn of(
        last_n: NonZeroU32,
        before: Option<&OwedInstances>,
        served: &HashMap<AttributeName, ServedInstances>,
        past: Option<BTreeSet<&AttributeName>>,
    ) -> LeftToServe {
        let names = match (past, before) {
            (Some(past), _) => past,
            // Any Attribute the pages before left owed may hold more.
            (None, Some(before)) => before.attributes().into_iter().collect(),
            (None, None) => return LeftToServe::Unknown,
        };
        let owed = names.into_iter().filter_map(|name| {
            let entitled = before.map_or(last_n.get(), |before| before.of_every_dataset(name));
            let served = served.get(name).and_then(|served| served.served).unwrap_or(0);
            let left = u64::from(entitled).saturating_sub(served);
            Some(OwedAttribute {
                attribute: name.clone(), // clone: the request that continues the page outlives it
                counted: CountedInstances::EveryDataset,
                owed: NonZeroU32::new(u32::try_from(left).ok()?)?,
            })
        });
        OwedInstances::of(owed.collect()).map_or(LeftToServe::Nothing, LeftToServe::Some)
    }
}

/// The Attributes `histories` hold an instance of in `window`.
fn attributes_within(window: TemporalWindow, histories: &[TemporalHistory]) -> HashSet<AttributeName> {
    let instances = histories
        .iter()
        .filter_map(TemporalHistory::instances)
        .flat_map(TemporalDocument::axis_instances);
    // clone: the names outlive the answers they are read from
    instances
        .filter(|(_, instance)| instance.lies_within(window))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Name in `page` each Attribute of `owed` it doesn't name, as one without an instance of the family `latest`, the answers of the sources with the latest instances past it, say it has.
fn name_owed<'h>(page: &mut TemporalHistory, latest: impl Iterator<Item = &'h TemporalHistory>, owed: &OwedInstances) {
    let TemporalHistory::Instances(page) = page else {
        return;
    };
    let families: HashMap<&AttributeName, Option<AttributeType>> = latest
        .filter_map(TemporalHistory::instances)
        .flat_map(TemporalDocument::axis_instances)
        .map(|(name, instance)| (name, instance.family()))
        .collect();
    // clone: the names are looked up once the page is taken apart
    let named: HashSet<AttributeName> = page.named_attributes().cloned().collect();
    let (entity, system_times, mut emptied) = mem::take(page).into_parts();
    let unnamed = owed.attributes().into_iter().filter(|name| !named.contains(*name));
    // clone: the page outlives the list of what it owes
    emptied.extend(unnamed.filter_map(|name| Some((name.clone(), *families.get(name)?))));
    *page = TemporalDocument::new(entity, system_times, emptied);
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::retrieved_rest::{LeftToServe, PastThePage, attributes_within, name_owed},
        test_history::held_history,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::temporal::{
        owed_instances::OwedInstances,
        window::{TemporalWindow, TimeInterval},
    };
    use andromeda_temporal::owed_names::ServedInstances;
    use sonic_rs::json;
    use std::{collections::HashMap, num::NonZeroU32};

    /// Clause 5.7.3.4 counts a `lastN` of each Attribute, so a page owes each that
    /// holds more what it hasn't served of it. One that has had it all is out of the
    /// list, however much more it holds, and so is one that holds nothing more.
    #[test]
    fn a_page_owes_each_attribute_what_it_has_not_served_of_it() {
        let named = |name: &str| -> AttributeName { name.parse().expect("a valid name") };
        let last_n = NonZeroU32::new(15).expect("a positive lastN");
        for (before, served, past, left) in [
            (None, &[("speed", Some(10))][..], Some(&["speed", "fuel"][..]), Some("15 fuel|5 speed")),
            (Some("15 fuel|5 speed"), &[("speed", Some(5))], Some(&["speed", "fuel"]), Some("15 fuel")),
            (Some("15 fuel"), &[("fuel", Some(10))], Some(&["fuel"]), Some("5 fuel")),
            (Some("15 fuel|5 speed"), &[("speed", Some(5)), ("fuel", Some(12))], Some(&["speed"]), None),
            (None, &[("speed", Some(10))], Some(&[]), None),
            (None, &[("speed", None)], Some(&["speed"]), Some("15 speed")),
            (Some("15 fuel|5 speed"), &[("speed", Some(5))], None, Some("15 fuel")),
        ] {
            let before: Option<OwedInstances> = before.map(|before| before.parse().expect("a list of owed instances"));
            let served: HashMap<AttributeName, ServedInstances> = served
                .iter()
                .map(|(name, served)| (named(name), ServedInstances { served: *served, past: true }))
                .collect();
            let past: Option<Vec<AttributeName>> = past.map(|past| past.iter().map(|name| named(name)).collect());
            let past = past.as_ref().map(|past| past.iter().collect());
            let expected = left.map_or(LeftToServe::Nothing, |left| LeftToServe::Some(left.parse().expect("a list of owed instances")));
            pretty_assertions::assert_eq!(LeftToServe::of(last_n, before.as_ref(), &served, past), expected);
        }
        let unknown = LeftToServe::of(last_n, None, &HashMap::new(), None);
        pretty_assertions::assert_eq!(unknown, LeftToServe::Unknown);
    }

    /// A source may answer more than the rest it was asked for.
    #[tokio::test]
    async fn an_attribute_is_past_the_page_by_an_instance_in_the_rest_of_the_window() {
        let observed = |hour: u32| json!([{"type": "Property", "value": 1, "observedAt": format!("2026-11-06T{hour:02}:00:00Z")}]);
        let answered = held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"}],
            "https://example.com/fuel": observed(8),
            "https://example.com/speed": observed(12),
        }))
        .await;
        let window = TemporalWindow::builder()
            .interval(TimeInterval::Before("2026-11-06T12:00:00Z".parse().expect("a valid instant")))
            .timeproperty(TimeProp::Observed)
            .build();
        let names: Vec<String> = attributes_within(window, &[answered]).iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(names, ["https://example.com/fuel"]);
    }

    /// A source that names an Attribute without an instance says that its instances lie past
    /// where it stops. It may leave another one out, so it is asked all the same.
    #[tokio::test]
    async fn a_source_that_says_where_it_stops_is_asked_for_the_rest_whatever_it_names() {
        let speed = json!([{"type": "Property", "value": 1, "observedAt": "2026-11-06T12:00:00Z"}]);
        let telling = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "https://example.com/speed": speed, "https://example.com/fuel": []});
        let silent = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "https://example.com/speed": speed});
        let ranged = || {
            let range = "DateTime 2026-11-06T23:00:00Z-2026-11-06T12:00:00Z/15".parse().expect("a content range");
            vec![PartialPage::Ranged(range)]
        };
        let answered = |name: &str, entity: &TemporalHistory, partial_pages| ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities: vec![entity.clone()],
            warnings: Vec::new(),
            linked_map: None,
            partial_pages,
        };
        let (telling, silent) = (held_history(telling).await, held_history(silent).await);
        let answers = [
            answered("whole", &silent, Vec::new()),
            answered("stops", &silent, ranged()),
            answered("names", &telling, ranged()),
            answered("endless", &silent, vec![PartialPage::Unranged]),
        ];
        let past = PastThePage::of(&answers, None);
        let stopping: Vec<String> = past.stopping.iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(
            stopping,
            ["urn:ngsi-ld:ContextSourceRegistration:stops", "urn:ngsi-ld:ContextSourceRegistration:names"]
        );
        let named: Vec<String> = past.named.iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(named, ["https://example.com/fuel"]);
    }

    #[tokio::test]
    async fn a_page_names_each_attribute_it_owes_and_holds_nothing_of() {
        let observed = |hour: u32| json!([{"type": "Property", "value": 1, "observedAt": format!("2026-11-06T{hour:02}:00:00Z")}]);
        let mut page = held_history(json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "https://example.com/speed": observed(12)})).await;
        let latest = held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "https://example.com/speed": observed(11),
            "https://example.com/fuel": observed(8),
            "https://example.com/brand": observed(7),
        }))
        .await;
        let owed: OwedInstances = "4 https://example.com/speed|5 https://example.com/fuel"
            .parse()
            .expect("a list of owed instances");
        name_owed(&mut page, [latest].iter(), &owed);
        let page = page.into_instances().expect("a page of instances");
        let named: Vec<String> = page.named_attributes().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(named, ["https://example.com/speed", "https://example.com/fuel"]);
        let families: Vec<Option<AttributeType>> = page.emptied().values().copied().collect();
        pretty_assertions::assert_eq!(families, [Some(AttributeType::Property)]);
        pretty_assertions::assert_eq!(page.instance_count(), 1);
    }
}
