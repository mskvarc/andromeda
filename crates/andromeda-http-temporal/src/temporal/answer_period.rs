//! The one whole-range period of a distributed aggregated answer (clause
//! 4.5.19.1).
//!
//! An aggregate without `aggrPeriodDuration` is of the whole range of the
//! query, one range for every aggregate of the answer, whoever computed it. A
//! side the query leaves open is the extreme instant the answer holds, which
//! every holder tells of its own part alone. The parts are closed once, over
//! the page answered, so an entity on another page moves nothing.
//!
//! What this broker aggregated names the instants it is of. A Context Source
//! closes the aggregates of its answer to one range too, so it tells where
//! they lie only while this answer holds all of that one. It holds less where
//! `pick`, `omit` or the `attrs` of a split query took an Attribute away, or
//! the page an entity, and a source none of whose methods obtained a value
//! names no period at all. Those aggregates are open until their source counts
//! their instances, unless what is known reaches as far as they do.
//!
//! Under `lastN` an entity aggregated here from several parts can lose the instances
//! of a source at the side the query leaves open to the past, so an answer that
//! holds one tells nothing of where the others start.

use crate::temporal::{ProblemResponse, collect_temporal_warnings, whole_range_cut::WholeRangeCut};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{aggregated_entity::AggregatedTemporalEntity, period_bounds::PeriodBounds, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_render::temporal::whole_range::WholeRange;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// Whether `params` asks for aggregates over the whole time range, one period
/// for the answer.
pub(super) fn is_of_the_whole_range(params: &TemporalQueryParameters) -> bool {
    params.aggr_period_duration.is_none() && params.parse_format().is_ok_and(|format| format.is_aggregated())
}

/// The aggregates one answer of a source holds.
#[derive(Debug)]
struct AnsweredAggregates {
    /// The registration that led to the source.
    registration: Option<Identifier>,
    /// The entities it aggregated an Attribute of.
    entities: HashSet<Identifier>,
    /// The Attributes aggregated, by the names the request context gives them.
    attributes: HashSet<AttributeName>,
    /// The range of the periods it names; `None` when it names none.
    period: Option<PeriodBounds>,
}

impl AnsweredAggregates {
    /// The aggregates of `answer`; `None` when it holds none.
    fn of(answer: &ForwardedTemporalEntities) -> Option<AnsweredAggregates> {
        let aggregated: Vec<&AggregatedTemporalEntity> = aggregates(&answer.entities).filter(|entity| !entity.is_empty()).collect();
        // clone: what is known of the answer outlives it, once the merge has taken its entities
        (!aggregated.is_empty()).then(|| AnsweredAggregates {
            registration: answer.registration_id.clone(),
            entities: aggregated.iter().map(|entity| entity.id.clone()).collect(),
            attributes: aggregated.iter().flat_map(|entity| entity.attrs.keys()).cloned().collect(),
            period: PeriodBounds::widest(aggregated.iter().filter_map(|entity| entity.period_span())),
        })
    }

    /// Whether the period the answer names is the one of what `shown` holds of
    /// it: that is all of it.
    fn tells_where_it_lies(&self, shown: &ShownAggregates<'_>) -> bool {
        self.period.is_some()
            && self.entities.iter().all(|entity_id| shown.entities.contains(entity_id))
            && self.attributes.iter().all(|attribute| shown.attributes.contains(attribute))
    }
}

/// The aggregates the sources of a read computed.
#[derive(Debug, Default)]
pub(super) struct SourceAggregates {
    /// The ones of each answer.
    answers: Vec<AnsweredAggregates>,
    /// The entities whose aggregates in the answer of this broker are a
    /// source's own.
    computed_there: HashSet<Identifier>,
    /// Whether any source stopped short of the window (clause 6.3.10).
    stops_short: bool,
    /// Whether `lastN` leaves out the earliest instances of an entity aggregated
    /// here, which its sources counted.
    leaves_out_the_earliest: bool,
}

impl SourceAggregates {
    /// The ones of `sources`, asked for `params`, `computed_here` saying which
    /// entities this broker aggregated a part of itself; none where each period has
    /// a place of its own, which nothing here is read for.
    pub(super) fn of(params: &TemporalQueryParameters, sources: &[ForwardedTemporalEntities], computed_here: impl Fn(&Identifier) -> bool) -> SourceAggregates {
        if !is_of_the_whole_range(params) {
            return SourceAggregates::default();
        }
        let answers: Vec<AnsweredAggregates> = sources.iter().filter_map(AnsweredAggregates::of).collect();
        SourceAggregates {
            // clone: the set outlives the answers it is read from
            computed_there: answers
                .iter()
                .flat_map(|answer| &answer.entities)
                .filter(|entity_id| !computed_here(entity_id))
                .cloned()
                .collect(),
            stops_short: sources.iter().any(ForwardedTemporalEntities::stops_short),
            leaves_out_the_earliest: params.last_n.is_some(),
            answers,
        }
    }

    /// The entities of `answer` whose aggregates a source computed.
    pub(super) fn computed_there<'h>(&self, answer: &'h [TemporalHistory]) -> Vec<&'h TemporalHistory> {
        answer
            .iter()
            .filter(|history| history.id().is_some_and(|entity_id| self.computed_there.contains(entity_id)))
            .collect()
    }

    /// The answers that hold aggregates of `entity_id`.
    fn answers_of<'s>(&'s self, entity_id: &'s Identifier) -> impl Iterator<Item = &'s AnsweredAggregates> {
        self.answers.iter().filter(move |answer| answer.entities.contains(entity_id))
    }

    /// Whether it is known where the aggregates of `entity_id` lie that `shown`
    /// holds, of a query over `interval`.
    fn tell_where_it_lies(&self, entity_id: &Identifier, shown: &ShownAggregates<'_>, interval: TimeInterval) -> bool {
        let shortened = |answer: &AnsweredAggregates| {
            self.leaves_out_the_earliest && interval.opening().is_none() && !answer.entities.iter().all(|entity| self.computed_there.contains(entity))
        };
        !self.computed_there.contains(entity_id) || self.answers_of(entity_id).all(|answer| answer.tells_where_it_lies(shown) && !shortened(answer))
    }
}

/// What an answer shows of the aggregates gathered for it. `pick`, `omit` and
/// `attrs` keep or take away an Attribute of every entity alike.
#[derive(Debug)]
struct ShownAggregates<'h> {
    /// The entities it holds.
    entities: HashSet<&'h Identifier>,
    /// The Attributes it holds of any.
    attributes: HashSet<&'h AttributeName>,
}

impl<'h> ShownAggregates<'h> {
    /// What `answer` shows.
    fn of(answer: &'h [TemporalHistory]) -> ShownAggregates<'h> {
        ShownAggregates {
            entities: aggregates(answer).map(|entity| &entity.id).collect(),
            attributes: aggregates(answer).flat_map(|entity| entity.attrs.keys()).collect(),
        }
    }
}

/// The aggregates of an answer of which nothing says where they lie, and whom
/// to ask.
#[derive(Debug, Default)]
pub(super) struct OpenAggregates {
    /// The entities, each with the period its source reported.
    entities: HashMap<Identifier, Option<PeriodBounds>>,
    /// The Attributes the answer shows of them.
    attributes: HashSet<AttributeName>,
    /// The registrations that led to them.
    registrations: HashSet<Identifier>,
}

impl OpenAggregates {
    /// The query of `params` for what says where they lie.
    fn counting(&self, params: &TemporalQueryParameters) -> TemporalQueryParameters {
        params.counting_in_window(
            in_text_order(&self.attributes, AttributeName::as_str),
            in_text_order(self.entities.keys(), Identifier::as_str),
        )
    }

    /// The registrations asked: those that led to the aggregates, but for the
    /// ones of `failing`, whose source gave an earlier request no answer.
    fn registrations(&self, failing: &[Identifier]) -> Vec<Identifier> {
        in_text_order(
            self.registrations.iter().filter(|registration| !failing.contains(registration)),
            Identifier::as_str,
        )
    }
}

/// `held` in the order of its text, so that one answer is always followed up by
/// the same request.
fn in_text_order<'h, T: Clone + 'h>(held: impl IntoIterator<Item = &'h T>, text: impl Fn(&T) -> &str) -> Vec<T> {
    // clone: the request owns the names it is made of
    let mut ordered: Vec<T> = held.into_iter().cloned().collect();
    ordered.sort_unstable_by(|left, right| text(left).cmp(text(right)));
    ordered
}

/// The one period of an answer, as far as it is known.
#[derive(Debug)]
pub(super) struct AnswerPeriod {
    /// The interval whose bounds are those of the period.
    interval: TimeInterval,
    /// The range of what is known.
    known: Option<PeriodBounds>,
    /// What isn't.
    open: OpenAggregates,
}

impl AnswerPeriod {
    /// The period of `answer`, the page answered to a query over `interval`,
    /// some of whose aggregates are those of `sources`. `ends` says where the
    /// Attributes shown of an entity end, when anything told it.
    ///
    /// Where a source stopped short of the window, `answer` is of the part of it
    /// `cut` says. Where nothing says it, no bound of the query is where the answer
    /// ends, and it is closed to the periods reported.
    pub(super) fn of(
        (interval, cut): (TimeInterval, Option<&WholeRangeCut>),
        answer: &[TemporalHistory],
        sources: &SourceAggregates,
        ends: &HashMap<Identifier, DateTime<Utc>>,
    ) -> AnswerPeriod {
        let mut period = AnswerPeriod {
            interval: if sources.stops_short {
                cut.map_or(TimeInterval::Unbounded, WholeRangeCut::interval)
            } else {
                interval
            },
            known: None,
            open: OpenAggregates::default(),
        };
        let bounded = interval.opening().is_some() && interval.closing().is_some();
        let shown = ShownAggregates::of(answer);
        let mut open: Vec<(&AggregatedTemporalEntity, Option<PeriodBounds>)> = Vec::new();
        for entity in aggregates(answer).filter(|entity| !entity.is_empty()) {
            let reported = entity.period_span().map(|span| span.bounded_by(period.interval));
            if bounded || sources.stops_short || sources.tell_where_it_lies(&entity.id, &shown, interval) {
                period.learn(reported);
            } else if let Some(end) = ends.get(&entity.id) {
                period.learn(Some(ending_at(reported, *end).bounded_by(period.interval)));
            } else {
                open.push((entity, reported));
            }
        }
        for (entity, reported) in open {
            if !period.reaches(reported) {
                period.leave_open(entity, reported, sources);
            }
        }
        period
    }

    /// Widen what is known by `span`.
    fn learn(&mut self, span: Option<PeriodBounds>) {
        self.known = PeriodBounds::widest(self.known.into_iter().chain(span));
    }

    /// Whether what is known reaches as far as `reported`, so that the
    /// aggregates reported with it move no side of the answer's period.
    fn reaches(&self, reported: Option<PeriodBounds>) -> bool {
        self.known.zip(reported).is_some_and(|(known, reported)| known.covers(&reported))
    }

    /// Leave the aggregates of `entity` open, which `sources` computed and
    /// reported with the period `reported`.
    fn leave_open(&mut self, entity: &AggregatedTemporalEntity, reported: Option<PeriodBounds>, sources: &SourceAggregates) {
        // clone: the question outlives the answer it is about, which is closed once it is settled
        self.open.entities.insert(entity.id.clone(), reported);
        self.open.attributes.extend(entity.attrs.keys().cloned());
        self.open
            .registrations
            .extend(sources.answers_of(&entity.id).filter_map(|answer| answer.registration.clone()));
    }

    /// The aggregates to ask about; `None` when the period is known.
    fn open(&self) -> Option<&OpenAggregates> {
        (!self.open.entities.is_empty()).then_some(&self.open)
    }

    /// Settle the open aggregates `counted` says where they lie of, what the
    /// sources answered [`OpenAggregates::counting`] with. One it doesn't tell
    /// of, or stops short of, keeps the period reported with it.
    ///
    /// An instance that came in after an aggregate was computed is none it
    /// holds, so no aggregate lies outside the period reported with it.
    fn settle(&mut self, counted: &[ForwardedTemporalEntities]) {
        let mut spans: HashMap<&Identifier, PeriodBounds> = HashMap::new();
        let whole = counted.iter().filter(|answer| !answer.stops_short());
        for entity in whole.flat_map(|answer| aggregates(&answer.entities)) {
            if let Some(span) = entity.period_span().map(|span| span.bounded_by(self.interval)) {
                spans
                    .entry(&entity.id)
                    .and_modify(|held| *held = PeriodBounds::widest([*held, span]).unwrap_or(span))
                    .or_insert(span);
            }
        }
        for (entity_id, span) in spans {
            if let Some(reported) = self.open.entities.remove(entity_id) {
                self.learn(reported.map_or(Some(span), |reported| reported.shared_with(span).or(Some(reported))));
            }
        }
    }

    /// Close every aggregate of `answer` to the period.
    fn close(self, answer: &mut [TemporalHistory]) {
        let reported = self.open.entities.into_values().flatten();
        let range = WholeRange::over(self.interval, self.known.into_iter().chain(reported));
        for entity in aggregates_mut(answer) {
            range.close_entity(entity);
        }
    }
}

/// The sources of a read, which can be asked where the aggregates they computed
/// lie.
pub(super) trait CountingSources: Sync {
    /// What the sources of `registrations` answer `counting` with.
    ///
    /// # Errors
    ///
    /// The classified failure of the forwarding.
    fn count(
        &self,
        counting: TemporalQueryParameters,
        registrations: Vec<Identifier>,
    ) -> impl Future<Output = Result<Vec<ForwardedTemporalEntities>, ProblemResponse>> + Send;
}

impl AnswerPeriod {
    /// Close every aggregate of `answer`, the page the read of `params` is answered
    /// with, to the period, once those of `sources` that nothing tells the place of
    /// are asked, and answer the clause 6.3.17 warnings of asking. The
    /// registrations of `failing`, whose source gave an earlier request no answer,
    /// are not.
    ///
    /// # Errors
    ///
    /// The failures of [`CountingSources::count`].
    pub(super) async fn close_asking(
        mut self,
        params: &TemporalQueryParameters,
        failing: &[Identifier],
        sources: &impl CountingSources,
        answer: &mut [TemporalHistory],
    ) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
        let asked = self.open().map(|open| (open.counting(params), open.registrations(failing)));
        let mut warnings = Vec::new();
        if let Some((counting, registrations)) = asked.filter(|(_, registrations)| !registrations.is_empty()) {
            let counted = sources.count(counting, registrations).await?;
            warnings = collect_temporal_warnings(&counted);
            self.settle(&counted);
        }
        self.close(answer);
        Ok(warnings)
    }
}

/// The period `reported` with aggregates whose last instance is at `end`. A
/// source whose methods obtained no value for them reports none, and holds
/// that instance all the same.
fn ending_at(reported: Option<PeriodBounds>, end: DateTime<Utc>) -> PeriodBounds {
    reported.map_or(PeriodBounds { start: end, end }, |reported| PeriodBounds {
        start: reported.start,
        end: reported.end.min(end),
    })
}

/// The aggregated entities of `histories`.
fn aggregates(histories: &[TemporalHistory]) -> impl Iterator<Item = &AggregatedTemporalEntity> {
    histories.iter().filter_map(|history| match history {
        TemporalHistory::Aggregates(entity) => Some(entity),
        TemporalHistory::Instances(_) => None,
    })
}

/// The aggregated entities of `histories`, mutably.
fn aggregates_mut(histories: &mut [TemporalHistory]) -> impl Iterator<Item = &mut AggregatedTemporalEntity> {
    histories.iter_mut().filter_map(|history| match history {
        TemporalHistory::Aggregates(entity) => Some(entity),
        TemporalHistory::Instances(_) => None,
    })
}

#[cfg(test)]
mod tests;
