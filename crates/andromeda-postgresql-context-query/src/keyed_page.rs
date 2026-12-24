//! The page of an entity query whose `q` holds conjuncts an index answers:
//! an equality with one operand on an attribute's own value or on a
//! sub-attribute, a `~=` on an attribute's own value, an ordering or a range
//! on an attribute's own number, `DateTime`, `Date` or `Time` value,
//! the bare existence of an attribute, or a Linked Entity hop.
//!
//! The planner cannot price any of these terms (it underestimates a broad one
//! by orders of magnitude), so the page is a gated page:
//!
//! 1. for each keyed conjunct a B-tree yields, an equality on an attribute's
//!    own value or an ordering, the page counts the index entries bounding
//!    its candidates, up to [`SHORT_WALK`] + 1 of them, through an index-only
//!    scan of each typed field's B-tree. When they number at most
//!    [`SHORT_WALK`], the candidates are read and the page is cut from them,
//!    under the rest of `q`, so a term that rare never pays a walk. They come
//!    from the CTE the term's read after the walks stores them in, or as the
//!    term renders them when the carriers of `attrs` answer in place of that
//!    read. Among 719 663 stop times the 15 of one trip cut their page in 0.17 ms, where
//!    walking the selection first costs 2.9 to 5.7 ms. A count past the bound stops
//!    after 1 001 entries without visiting the heap, 0.2 ms for an equality
//!    100 000 of 500 000 Sensors hold, whose candidates PostgreSQL reads
//!    through a bitmap of every one of them in 10 ms, estimating 12 800;
//! 2. on a page whose rows carry no total, with no `orderBy`, over types the
//!    census counts, when `q` holds two or more keyed conjuncts, the first is
//!    one a B-tree yields and `current_attributes` changed little since its
//!    last vacuum, the walk of
//!    the members in page order past one hash of that conjunct's candidates,
//!    at most [`CANDIDATE_BOUND`] + 1 of them, when the verdict stored beside
//!    their count walks ([`walked_cut`](crate::walked_cut));
//! 3. the short walk probes the first [`SHORT_WALK`] Entities of the
//!    selection in page order, or under an Attribute ordering the first
//!    carriers in value order, for the whole `q`, its first keyed conjunct
//!    first;
//! 4. the continued walk probes the next [`CONTINUED_WALK`] the same way,
//!    when the short walk's matches project the page full within them;
//! 5. the index reads each keyed conjunct in turn
//!    ([`keyed_candidates`](andromeda_postgresql_query::q_predicate::keyed_term::keyed_candidates)):
//!    at most [`CANDIDATE_BOUND`] + 1 rows through the value and containment
//!    indexes, `idx_ca_sub_eq_keys` or the trigram indexes, each rechecked,
//!    from a range of a typed value index, or as carriers of an attribute
//!    name, each probed for a standing instance, or every Entity naming a
//!    linked entity the hop's inner term keeps. The page is cut from the
//!    selection narrowed to the first candidates within their bound, under
//!    the rest of `q`. On a page whose rows carry no total, with no
//!    `orderBy`, over types the census counts, a verdict stored beside the
//!    candidates' count chooses instead to walk the members in page order
//!    past one hash of the candidates when the census and a sample of the
//!    candidates make that faster
//!    ([`walked_cut`](crate::walked_cut));
//! 6. the full walk probes each Entity of the selection in page order for the
//!    whole `q`, when every read found more candidates than its bound. A hop's
//!    candidates are read whole, so no read follows it and the page has no
//!    full walk.
//!
//! A pattern, a sub-attribute equality and an existence are read only after
//! the walks, because a GIN gathers every posting before it yields the first
//! entry and a bound saves nothing of a common term's read, which a pattern
//! whose trigrams most values share pays at 70 to 150 ms. Neither is a hop,
//! whose read joins the linked entities to the instances naming them, since
//! under a bound the planner may drive it from the instances and probe each
//! outward. An equality's containment keys are a GIN too, counted after its
//! typed fields, so an operand few typed values and most structured values
//! hold pays their postings before the walk.
//!
//! A geo-query beside the keyed terms is read the way the geo page reads it:
//! its box hits of the selection's types first, at most 10 001 of them, and
//! the walks probe it on each Entity they yield. The box hits hold every
//! match, so an uncounted page walks the selection narrowed to them, each
//! probed for the whole `q` and the geo-query, and a counted one cuts the
//! page from them, each probed for the geo-query and filtered by `q`. Each
//! keyed read's branch tests the geo-query on each candidate by its key, and
//! the walk past a term's hashed candidates on each member among them.
//! Tested as the set of every match, it is hashed whole for the walks and
//! read whole by an index branch however few its candidates, and the short
//! walk visits every Entity before it fills its page when the matches are
//! few: among 500 000 Entities `status=="fail"` (100 000 holders) beside a
//! geo-query 111 meet takes 1 050 ms that way, and `temperature>39.99` (47)
//! beside one all of them meet 974 ms. The geo read comes first because its
//! box hits cost little to read past its bound, 9.4 ms for the 9 980 box hits
//! of a dense viewport, where a keyed read costs 6 to 28 ms and a broad
//! pattern 70 to 150 ms.
//!
//! The filters the walks test on each Entity they yield are read next, before
//! the keyed terms ([`filter_reads`](crate::filter_reads)): the carriers of an
//! `attrs` the census bounds, which answer, else the matches of a `scopeQ`.
//! A common term beside a scope no Entity holds then answers in 1.4 ms, where
//! the walk visits every Entity in 633 ms.
//!
//! Under an `orderBy` on one Attribute's own value, page order is the clause
//! 4.23.2 sort key, which no index yields, so a short walk in page order reads
//! and sorts every member before its first probe: `status=="fail"` among
//! 500 000 Sensors ordered by a number `temperature` takes 776 to 879 ms that
//! way, and one stop's 1 078 times among 719 663 stop times ordered by a
//! String `departureTime` 1 152 to 1 312 ms. Over an offset window whose
//! offset and limit together, the row read past the page included, stay
//! within the short walk's [`SHORT_WALK`], the short and the continued walk
//! visit the carriers of the Attribute in the order of its value index
//! instead, one walk per column a value index orders,
//! each opened only while its column holds every instance. A deeper window's
//! short walk visits none and nothing walks on, so its walks keep page order.
//! Every branch keeps the plain page's sort keys, so each page returns what
//! the plain sort returns:
//!
//! - a column held alone opens its walks, and the Sensor page fills within the
//!   short walk from about 500 carriers in value order, one Sensor in five
//!   holding `status=="fail"`. Clause 4.23.2 ranks an Entity without the
//!   Attribute after every value, so a walk over carriers that falls short
//!   leaves the page to the reads and the full walk, whose page order places
//!   such Entities, and neither the short nor the continued walk visits one;
//! - when no column is held alone, as for a String or a mix of kinds, both
//!   walks read nothing, so the page reads its bounded candidates before
//!   anything sorts the selection, each read cut and sorted by the plain
//!   keys, and only when every read passes its bound does the full walk sort
//!   the whole selection. The stop's page is cut from its 1 078 candidates
//!   without the sort of 719 663 stop times;
//! - an Attribute with no instance opens both gates, both walks read nothing,
//!   and the reads and the full walk answer.
//!
//! A cursor window, a deeper window and any other ordering keep the walks in
//! page order.

use crate::{
    entity_conditions::{GeoFilter, QFilter},
    entity_page::ProjectedPage,
    filter_reads::filter_read_before,
    gated_page::{GatedColumns, PageSource, gated_page},
    gated_reads::{CountedCut, CountedRead, GatedRead, GatedReads, IndexCut, IndexRead, LeadingRead, TermLead},
    geo_page::{GeoCandidates, GeoWalk, geo_probe, geo_read},
    page_walk::{PageWalk, walked_rows},
    value_order::ValueOrder,
    walk_selection::WalkOrder,
    walked_cut::hashed_walk,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    filter::compiled_filter::CompiledFilter,
    geo::compiled_geo_query::CompiledGeoQuery,
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{
    error::RenderError,
    one_time_gate::CandidateBound,
    q_predicate::{
        instance_scan::InstanceScan,
        keyed_term::{CandidateRead, CensusCount, KeyedCandidates},
        projection::{compile, compile_led_by},
    },
    query_names::QueryNames,
};
use sea_query::Condition;
use std::iter::once;

/// How many Entities the short walk probes, and how many index entries a
/// leading read counts before the page walks.
///
/// A term one Entity in ten holds fills a page of a hundred within it and
/// skips the bounded read a common term otherwise pays before its walk. Only
/// the first of two or more keyed terms reads its bounded candidates before
/// the short walk, for the walk past their hash that leads the page. The
/// candidates of an equality 100 000 of 500 000 Entities hold come from a
/// bitmap of every one of them, 15 to 20 ms for the bound's 10 000. A walk
/// that falls short costs 1.7 to 8.5 ms, a probe costing 1.7 µs for an
/// equality and 8.5 µs for three terms. A leading read whose entries stay
/// within the length probes no more candidates than the walk probes
/// Entities, and answers.
pub const SHORT_WALK: u32 = 1000;

/// How many Entities past the short walk the continued walk probes, when the
/// short walk's matches project the page full within them.
///
/// The short walk measures how densely the matches lie where the selection
/// starts. Among 80 000 Vehicles `speed>107;status=="moving"` keeps 34 of
/// the 1 000 it visits, and the next 2 247 fill a page of a hundred, so the
/// page takes 4.4 ms, where cutting it from the 8 672 `speed` candidates, each
/// probed for `status`, takes 26 ms. A page of a hundred walks on from 21
/// matches in the short walk, one in 48 Entities, the rate that fills it
/// within both walks, and when the matches thin past the short walk the walk
/// on probes fewer Entities than the bound's 10 000 candidates. While
/// `current_attributes` changed little since its last vacuum, the walk past
/// one hash of the 8 672 `speed` keys answers that page before the short
/// walk, reading 2 072 buffers where both walks read 15 014, the verdict's
/// sample of 64 candidates not counted, so both walks serve the page whose
/// table changes too often for that lead, whose sampled candidates the rest
/// of `q` mostly rejects, whose first term no B-tree yields, or whose `q`
/// holds one keyed term.
pub const CONTINUED_WALK: u32 = 4000;

/// The most candidates an index read hands to the page, however the index
/// yields them.
///
/// The bound trades two placements of the matches, which no count tells apart
/// before the read. Matches holding the last identifiers of the selection
/// make the walk probe nearly every Entity: among 500 000 Entities that costs
/// 0.3 to 0.9 s, where the index answers 10 000 such matches in 8 to 22 ms.
/// Matches spread through the selection fill the page soon into the walk, so
/// a term most Entities hold walks on every page, after reading the bound's
/// candidates: 10 000 of them cost about 6 ms from a value index, whether an
/// equality or a range reads it, and 28 ms as carriers of an attribute name,
/// where 50 000 cost 30 to 42 ms. A pattern whose trigrams most values share
/// gathers every posting first, 70 to 150 ms. A bound derived from the
/// selection's size serves one placement only at the other's cost.
pub const CANDIDATE_BOUND: u64 = 10_000;

/// The most candidates the index path hands to the page, by how they are
/// read: [`CANDIDATE_BOUND`] for every read but a hop's.
///
/// A Linked Entity hop's candidates are read whole. Each costs an entry of
/// the object's index and a heap visit, read from the linked entities its
/// inner term keeps through that term's own index, so the read grows with the
/// matches alone. The outward walk has no such bound: the planner estimates
/// the linked entities an inner term keeps from statistics that rarely hold
/// their values, and believing a few, it probes every Relationship instance
/// once per linked entity, which with thousands of them never finishes.
pub(crate) const fn page_bound(read: CandidateRead) -> CandidateBound {
    match read {
        CandidateRead::Rechecked | CandidateRead::Ranged | CandidateRead::Probed => CandidateBound::AtMost(CANDIDATE_BOUND),
        CandidateRead::Linked => CandidateBound::Whole,
    }
}

/// What a keyed page reads: its `q`, the terms an index answers, the box hits
/// of a geo-query beside them, and the order its bounded walks visit the
/// selection in.
pub(crate) struct KeyedReads<'q> {
    /// The query's `q`.
    pub(crate) q: &'q CompiledFilter,
    /// The terms of `q` an index answers, in the order the page reads them.
    pub(crate) terms: Vec<KeyedCandidates<'q>>,
    /// The box hits of the query's geo-query, read before the terms; `None`
    /// when the query has no geo-query with instances to read.
    pub(crate) geo: Option<GeoCandidates<'q>>,
    /// The value order the short and the continued walk visit the selection
    /// in, `None` for page order.
    pub(crate) order: Option<ValueOrder>,
}

/// The projected page of `source` for a `q` with keyed terms, read in the
/// order `reads` lists them after the geo-query's box hits it names, and the
/// order its rows come back in, its rows carrying what `columns` asks for.
///
/// # Errors
///
/// Fails as rendering the plain page fails: a reference geometry with no EWKB
/// spelling, or a query-language rule a renderer decides first.
pub(crate) fn keyed_page(source: &PageSource<'_>, reads: KeyedReads<'_>, columns: GatedColumns) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let KeyedReads { q, terms, geo, order } = reads;
    let census = terms.first().map_or(CensusCount::Unbounded, |keyed| keyed.census);
    let probe = walk_probe(source, q, &terms);
    let order = order.map_or(WalkOrder::Page, WalkOrder::Value);
    match geo {
        None => {
            let walk = PageWalk {
                source: *source,
                walked: source.conditions(QFilter::Omitted, GeoFilter::Matched)?,
                probe,
                short: SHORT_WALK,
                continued: walk_on(columns),
                order,
            };
            let reads = term_reads(source, q, terms, None, columns)?;
            let reads = GatedReads(filter_read_before(source, GeoFilter::Matched, reads, census)?);
            gated_page(source, &walk, reads, columns, None)
        }
        Some(candidates) => {
            let geo_walk = GeoWalk::of(source);
            let walked_source = geo_walk.source(source);
            let walk = PageWalk {
                source: walked_source,
                walked: walked_source.conditions(QFilter::Omitted, GeoFilter::Omitted)?,
                probe: geo_probe(source, candidates.geo, Some(probe))?,
                short: SHORT_WALK,
                continued: walk_on(columns),
                order,
            };
            let reads = term_reads(source, q, terms, Some(candidates.geo), columns)?;
            let reads = once(GatedRead::AfterWalks(geo_read(source, candidates, columns.total)?))
                .chain(filter_read_before(source, GeoFilter::Probed, reads, census)?)
                .collect();
            gated_page(source, &walk, GatedReads(reads), columns, None)
        }
    }
}

/// The value order the bounded walks of a keyed page of `query` over `window`
/// visit the selection in: the order [`ValueOrder`] gives the query's
/// ordering, over an offset window needing at most [`SHORT_WALK`] matches,
/// the row read past the page counted. `None` keeps page order.
///
/// A page needing more than the short walk's length cannot fill within it, so
/// its short walk visits none and nothing walks on, and a value order would
/// add only the read of the occupied columns. A cursor's position is an
/// identifier no value order walks from.
pub(crate) fn walked_value_order(query: &CompiledEntityQuery, names: &QueryNames, window: &PageWindow) -> Option<ValueOrder> {
    match window.start {
        PageStart::Offset(offset) if u64::from(offset) + u64::from(window.limit) <= u64::from(SHORT_WALK) => ValueOrder::of(query, names),
        PageStart::Offset(_) | PageStart::Cursor(_) => None,
    }
}

/// How many Entities past the short walk a page whose rows carry `columns`
/// walks on: none when they carry the total. Its index branches count the
/// total as they read their candidates, and a page a walk answers leaves the
/// total to a count of its own, which reads them again. The counted page of
/// `speed>107;status=="moving"` among 80 000 Vehicles takes 40 ms walked on
/// and 35 ms cut from its candidates.
const fn walk_on(columns: GatedColumns) -> Option<u32> {
    match columns.total {
        CountPolicy::Emit => None,
        CountPolicy::Omit => Some(CONTINUED_WALK),
    }
}

/// `q` as the walks probe each Entity they visit, over [`walked_rows`], its
/// first keyed conjunct tested first, which rejects on one probe each Entity
/// it does not hold.
fn walk_probe(source: &PageSource<'_>, q: &CompiledFilter, terms: &[KeyedCandidates<'_>]) -> Condition {
    let walked = walked_rows(source.rows);
    let scan = InstanceScan::Walked(&walked);
    match terms.first() {
        Some(first) => compile_led_by(q.reading(), first.conjunct, &scan, source.names),
        None => compile(q.reading(), &scan, source.names),
    }
}

/// The reads of `terms` of `q`, each tried after the walks and, for a term
/// whose index entries a B-tree counts, before them as well, so a count
/// bounded by the short walk's length stops after as many entries. Each read
/// sorts its term's matches under every filter but its term, probing `geo`
/// on each when the page reads one, compiled once for both reads of a term.
/// After the walks, on a page whose rows carry what `columns` asks for, a
/// read chooses between that and the walk past one hash of the matches when
/// the page offers the walk ([`hashed_walk`]), and the first term's walk
/// also leads the page when a B-tree counts its entries and a second keyed
/// term follows it ([`TermLead::of_terms`]).
fn term_reads(
    source: &PageSource<'_>,
    q: &CompiledFilter,
    terms: Vec<KeyedCandidates<'_>>,
    geo: Option<&CompiledGeoQuery>,
    columns: GatedColumns,
) -> Result<Vec<GatedRead>, RenderError> {
    let filter = geo.map_or(GeoFilter::Matched, |_| GeoFilter::Probed);
    let leads = TermLead::of_terms(terms.len());
    terms
        .into_iter()
        .zip(leads)
        .map(|(keyed, lead)| {
            let narrowed = source.condition(QFilter::Except(keyed.conjunct), filter)?;
            let bound = page_bound(keyed.read);
            let hashed = hashed_walk(source, q, keyed.conjunct, geo, columns, bound)?;
            Ok(match keyed.entries {
                Some(entries) => GatedRead::Counted(CountedRead {
                    leading: LeadingRead {
                        entries,
                        candidates: keyed.select,
                        narrowed,
                    },
                    bound,
                    cut: CountedCut::of(hashed, lead),
                }),
                None => GatedRead::AfterWalks(IndexRead {
                    candidates: keyed.select,
                    bound,
                    cut: IndexCut::of_term(narrowed, hashed),
                }),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{EntityQuery, build_query},
        entity_total::{EntityTotal, TotalCount},
        geo_page_fixtures::{built, filtered, first_page, head_order, ordering_term, own_value, past_first_sensor, reference_reading, sensors_within_square},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        filter::{
            Filter,
            compiled_filter::CompiledFilter,
            language_matching::LanguageMatching,
            reading::source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
        },
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        ordering::ordering_direction::OrderingDirection,
        page_window::PageWindow,
        scope::scope_query::ScopeQuery,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_query::{
        attribute_carriers::AttributeCarriers,
        geo_reference::ReferenceReading,
        ordering::ordering_reach::OrderingReach,
        query_names::QueryNames,
    };
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, SelectStatement, Value};

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [
                    ("temperature", 12),
                    ("source", 13),
                    ("hasTrip", 14),
                    ("status", 15),
                    ("speed", 16),
                    ("hasStop", 17),
                    ("departureTime", 18),
                ]
                .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            types: ResolvedNames::from_pairs([("https://example.com/Sensor".parse().expect("valid type name"), EntityTypeNameKey::from(3))]),
            ..QueryNames::default()
        }
    }

    fn query(q: &str) -> CompiledEntityQuery {
        let mut query = CompiledEntityQuery::builder().selection(EntitySelection::builder().build()).build();
        query.selection.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(q.parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        query
    }

    fn trips(numbers: &[u8]) -> Option<SourceHeldTargets> {
        SourceHeldTargets::new(numbers.iter().map(|n| format!("urn:ngsi-ld:Trip:{n}").parse().expect("an identifier")))
    }

    fn named_trips(numbers: &[u8], holders: TargetHolders) -> Vec<NamedTargets> {
        trips(numbers).map(|trips| NamedTargets::new(trips, holders)).into_iter().collect()
    }

    fn iri(name: &str) -> IriBuf {
        IriBuf::new(format!("https://example.com/{name}")).expect("valid IRI")
    }

    /// `q` over the Sensors.
    fn sensors(q: &str) -> CompiledEntityQuery {
        let mut query = query(q);
        query.selection.selectors = vec![
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri("Sensor").into())))
                .build(),
        ];
        query
    }

    /// The first page of a hundred, read with the one Entity past it that
    /// tells whether a next page exists.
    fn first_hundred() -> PageWindow {
        PageWindow::offset(101, 0)
    }

    /// The leading read counts the trip's index entries up to one past the
    /// short walk's length and, when they fit, cuts the page from its
    /// candidates under no gate a walk sets, so a rare term pays no walk. Past
    /// that length the short walk answers a common term, then the continued
    /// walk and the bounded read.
    #[test]
    fn a_rare_term_is_cut_from_its_leading_read_before_any_walk() {
        let built = build_query(
            &ContextTarget::Live,
            &sensors("\"https://example.com/hasTrip\"==urn:ngsi-ld:GtfsTrip:36010_01_17_18983"),
            &first_hundred(),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-rare-term-is-cut-from-its-leading-read-before-any-walk", built.select);
    }

    /// Both conjuncts are read through a B-tree, so both lead. A short walk
    /// keeping 21 of the 101 matches the page needs projects it full within
    /// the next 4 000 Entities, which the continued walk visits past the
    /// first 1 000, needing 80 matches at most.
    ///
    /// The first term's walk past its hashed keys is tried after the leading
    /// reads and before the continued walk, once both counts passed the short
    /// walk's length, and probes `status` alone; the short walk opens only
    /// past it. Once the walks fell short each trailing read chooses its cut,
    /// the first term's behind the same verdict.
    ///
    /// Both conjuncts are read after the walks, so each leading branch
    /// narrows to the candidates its term's trailing read stores, and no
    /// candidates are rendered inside a branch. The first term's read
    /// gathers its candidates into one array, which its lead, its leading
    /// branch, the verdict's sample and both branches of its cut take as it
    /// is stored. Each walk's matches and each bounded read's candidates are
    /// counted once, beside them, and every gate reads that count.
    #[test]
    fn a_short_walk_that_falls_short_walks_on_past_the_entities_it_visited() {
        assert_statement_snapshot!(
            "keyed-page-a-short-walk-that-falls-short-walks-on-past-the-entities-it-visited",
            page_of(&moving_fast_sensors(), &first_hundred())
        );
    }

    /// A String ordering has no index, so the stop leads alone, and the walks
    /// probe it before the departure times.
    #[test]
    fn a_stop_window_reads_the_stop_first_and_probes_it_first() {
        let built = build_query(
            &ContextTarget::Live,
            &sensors(
                "\"https://example.com/hasStop\"==urn:ngsi-ld:GtfsStop:000000055300004;\"https://example.com/departureTime\">=\"07:00:00\";\"https://example.com/departureTime\"<\"08:00:00\"",
            ),
            &first_hundred(),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-stop-window-reads-the-stop-first-and-probes-it-first", built.select);
    }

    /// A page needing more matches than the short walk visits Entities
    /// cannot fill there, so its short walk visits none and nothing walks on,
    /// while its leading read still answers a rare term.
    #[test]
    fn a_page_deeper_than_the_short_walk_still_reads_its_leading_candidates() {
        let built = build_query(
            &ContextTarget::Live,
            &sensors("\"https://example.com/status\"==\"moving\""),
            &PageWindow::offset(101, 2000),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        let sql = built.select.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("\"continued_walk\""), "{sql}");
        assert_statement_snapshot!("keyed-page-a-page-deeper-than-the-short-walk-still-reads-its-leading-candidates", built.select);
    }

    /// Clause 6.3.13: a first page whose rows carry the total counts it on
    /// its index branches, so it never walks on; past a cursor the total is a
    /// count of its own, and the page walks on as an uncounted one does.
    #[test]
    fn a_page_whose_rows_carry_the_total_never_walks_on() {
        let q = sensors("\"https://example.com/speed\">107;\"https://example.com/status\"==\"moving\"");
        let walks_on = |window: &PageWindow, count: CountPolicy| {
            build_query(&ContextTarget::Live, &q, window, count, &names(), OrderingReach::Whole)
                .expect("valid entity query")
                .select
                .to_string(PostgresQueryBuilder)
                .contains("\"continued_walk\"")
        };
        let past_a_cursor = PageWindow::after(101, "urn:ngsi-ld:Sensor:001".parse().expect("valid URI"));
        assert!(!walks_on(&first_hundred(), CountPolicy::Emit));
        assert!(walks_on(&first_hundred(), CountPolicy::Omit));
        assert!(walks_on(&past_a_cursor, CountPolicy::Emit));
    }

    /// A pattern, a sub-attribute equality and an existence are read through
    /// a GIN and a hop through a join, so none leads.
    #[test]
    fn only_a_term_a_b_tree_yields_in_order_leads() {
        for (term, q) in [
            ("pattern", "\"https://example.com/status\"~=\"mov.*\""),
            (
                "sub-attribute-equality",
                "\"https://example.com/temperature\".\"https://example.com/source\"==\"sensor-43\"",
            ),
            ("existence", "\"https://example.com/temperature\""),
            ("hop", "\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\""),
        ] {
            let built = build_query(
                &ContextTarget::Live,
                &sensors(q),
                &first_hundred(),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_statement_snapshot!(format!("keyed-page-only-a-term-a-b-tree-yields-in-order-leads-{term}"), built.select);
        }
    }

    /// `q=status=="fail"` beside `attrs=temperature`, of `selected` types.
    fn failing_beside_attrs(selected: &[&str]) -> CompiledEntityQuery {
        let mut query = query("\"https://example.com/status\"==\"fail\"");
        query.selection.selectors = selected
            .iter()
            .map(|ty| EntityConstraint::builder().type_selection(Some(TypeSelection::single(iri(ty).into()))).build())
            .collect();
        query.selection.attrs = vec![iri("temperature")];
        query
    }

    /// The census counts 40 instances of `temperature` and 100 000 of
    /// `source`: the pattern's candidates fit the bound of 10 000, so it is
    /// keyed ahead of the canonical first conjunct, the existence of `source`,
    /// whose carriers pass it.
    #[test]
    fn a_census_count_within_its_bound_keys_a_later_conjunct() {
        let mut names = names();
        let read = [AttributeNameKey::from(12), AttributeNameKey::from(13)];
        names.carriers = AttributeCarriers::new(&read, [(AttributeNameKey::from(12), 40), (AttributeNameKey::from(13), 100_000)]);
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/source\";\"https://example.com/temperature\"~=\"text-71.*\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names,
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-census-count-within-its-bound-keys-a-later-conjunct", built.select);
    }

    /// Of a conjunction, each keyed conjunct is read in turn: the second
    /// read's branch opens only when the first read passed the bound of
    /// 10 000 and the second stayed within it, and the full walk only when
    /// both passed it.
    #[test]
    fn a_conjunction_tries_each_keyed_conjunct_in_turn() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"==\"x\";\"https://example.com/source\">1"),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-conjunction-tries-each-keyed-conjunct-in-turn", built.select);
    }

    /// A hop's candidates are read whole, so its branch opens whenever the
    /// reads before it passed their bounds, and the page has no full walk.
    #[test]
    fn a_hop_read_after_another_leaves_the_page_no_full_walk() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/source\">1;\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-hop-read-after-another-leaves-the-page-no-full-walk", built.select);
    }

    /// The full walk reads the selection in page order as a subquery behind
    /// `OFFSET 0` and probes each Entity outside it: from the cursor, or from
    /// the start with the offset cut outside.
    #[test]
    fn the_full_walk_walks_the_selection_in_page_order() {
        let q = query("\"https://example.com/temperature\"==\"x\"");
        for (index, window) in [
            PageWindow::offset(20, 40),
            PageWindow::after(20, "urn:ngsi-ld:Building:001".parse().expect("valid URI")),
        ]
        .into_iter()
        .enumerate()
        {
            let built = build_query(&ContextTarget::Live, &q, &window, CountPolicy::Omit, &names(), OrderingReach::Whole).expect("valid entity query");
            assert_statement_snapshot!(
                format!("keyed-page-the-full-walk-walks-the-selection-in-page-order-{}", index + 1),
                built.select
            );
        }
    }

    /// The page tries the short walk, then the bounded index, then the full
    /// walk, each gated on what the one before it found.
    #[test]
    fn a_keyed_equality_walks_short_then_probes_the_index() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\".\"https://example.com/source\"==\"sensor-43\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-keyed-equality-walks-short-then-probes-the-index", built.select);
    }

    /// Clause 6.3.13: the index branch reads every candidate before it cuts
    /// the window, so its rows carry the total; the short walk sees part of
    /// the selection and the full walk stops at the page, so theirs carry
    /// none and the count runs on its own.
    #[test]
    fn a_counted_keyed_page_carries_its_total_on_the_index_branch_alone() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"~=\"text-71.*\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert!(matches!(built.total, EntityTotal::OnPageRows { .. }), "the page carries the total it can");
        assert_statement_snapshot!("keyed-page-a-counted-keyed-page-carries-its-total-on-the-index-branch-alone", built.select);
    }

    #[test]
    fn an_uncounted_or_continued_keyed_page_carries_no_total() {
        let q = query("\"https://example.com/temperature\"~=\"text-71.*\"");
        let uncounted = build_query(
            &ContextTarget::Live,
            &q,
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-an-uncounted-or-continued-keyed-page-carries-no-total-1", uncounted.select);
        let continued = build_query(
            &ContextTarget::Live,
            &q,
            &PageWindow::after(100, "urn:ngsi-ld:Building:001".parse().expect("valid URI")),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-an-uncounted-or-continued-keyed-page-carries-no-total-2", continued.select);
        assert!(matches!(continued.total, EntityTotal::Counted(_)), "past a cursor the total is its own count");
    }

    #[test]
    fn the_page_reads_one_candidate_past_its_bound() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"~=\"text-71.*\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-the-page-reads-one-candidate-past-its-bound", built.select);
    }

    #[test]
    fn a_date_time_ordering_reads_its_candidates_from_a_range_of_its_index() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\">2024-01-15T12:00:00Z"),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("keyed-page-a-date-time-ordering-reads-its-candidates-from-a-range-of-its-index", built.select);
    }

    /// Clause 4.9 `q=attr`: the carriers of the name are each probed for a
    /// standing instance, so the index branch leaves the term out and the full
    /// walk keeps it.
    #[test]
    fn a_bare_existence_pages_through_the_carriers_of_its_name() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GatedBranches);
        assert_statement_snapshot!("keyed-page-a-bare-existence-pages-through-the-carriers-of-its-name", built.select);
    }

    /// The hop is read from the linked entities inward, every one of them,
    /// and the index branch leaves it out of the filter it applies to the
    /// candidates; the page has no full walk to probe it outward. Its inner
    /// equality is read through a B-tree on the linked entities and the walks
    /// test it by key, so the page keeps one generic plan.
    #[test]
    fn a_linked_entity_hop_pages_through_the_instances_naming_its_linked_matches() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!(
            "keyed-page-a-linked-entity-hop-pages-through-the-instances-naming-its-linked-matches",
            built.select
        );
    }

    /// The entities context sources hold are read beside the linked matches,
    /// through the same bounded read, and the walks test both. Their number
    /// decides how they are found, so the page is planned with its values.
    #[test]
    fn a_hop_that_reaches_context_sources_pages_through_the_instances_naming_what_they_hold() {
        let mut query = query("\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\";\"https://example.com/speed\">1");
        let q = query.selection.q.as_ref().expect("a filter");
        query.selection.q = Some(q.reaching(&|_, _| JudgedTargets {
            holding: named_trips(&[1, 2], TargetHolders::Sources),
            ..JudgedTargets::default()
        }));
        let built = build_query(
            &ContextTarget::Live,
            &query,
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GatedBranches);
        assert_statement_snapshot!(
            "keyed-page-a-hop-that-reaches-context-sources-pages-through-the-instances-naming-what-they-hold",
            built.select
        );
    }

    /// Clause 4.3.6.7: the store judges no entity assembled from its parts. The
    /// bounded read and the walks pass over it alike, and both test the
    /// Relationship for naming the ones that hold.
    #[test]
    fn a_page_passes_over_the_linked_entities_assembled_from_their_parts() {
        let mut query = query("\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\"");
        let q = query.selection.q.as_ref().expect("a filter");
        query.selection.q = Some(q.reaching(&|_, _| JudgedTargets {
            assembled: trips(&[1, 2]),
            holding: named_trips(&[2], TargetHolders::StoreAndSources),
        }));
        let built = build_query(
            &ContextTarget::Live,
            &query,
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-page-passes-over-the-linked-entities-assembled-from-their-parts", built.select);
    }

    /// The page is planned with the identifiers it passes over whether or not one
    /// of the assembled entities holds.
    #[test]
    fn a_page_passing_over_linked_entities_is_planned_with_their_identifiers() {
        for holding in [&[][..], &[2]] {
            let mut query = query("\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\"");
            let q = query.selection.q.as_ref().expect("a filter");
            query.selection.q = Some(q.reaching(&|_, _| JudgedTargets {
                assembled: trips(&[1, 2]),
                holding: named_trips(holding, TargetHolders::StoreAndSources),
            }));
            let built = build_query(
                &ContextTarget::Live,
                &query,
                &PageWindow::offset(100, 0),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_eq!(built.planning, StatementPlanning::GatedBranches, "{holding:?}");
        }
    }

    /// A Date is held as its fixed-width text, so its candidates range over the
    /// string index, and the index branch leaves the ordering out.
    #[test]
    fn a_date_ordering_pages_through_the_string_index() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"<=2024-01-15"),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-date-ordering-pages-through-the-string-index", built.select);
    }

    /// The index branch answers the keyed term with its candidates, so its
    /// filter leaves that term out and keeps the others.
    #[test]
    fn the_index_branch_leaves_out_the_term_its_candidates_answer() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\".\"https://example.com/source\"==\"sensor-43\";\"https://example.com/temperature\"!=1"),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-the-index-branch-leaves-out-the-term-its-candidates-answer", built.select);
    }

    /// A `~=` on an own value tries the short walk, then the trigram
    /// candidates, then the full walk, like a keyed equality.
    #[test]
    fn a_pattern_on_an_own_value_walks_short_then_probes_the_trigram_indexes() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"~=\"text-71.*\";\"https://example.com/temperature\"!=\"x\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GatedBranches);
        assert_statement_snapshot!("keyed-page-a-pattern-on-an-own-value-walks-short-then-probes-the-trigram-indexes", built.select);
    }

    /// Every branch cuts the same window over the same order, so whichever
    /// gate opens returns the page the plain statement would.
    #[test]
    fn a_pattern_page_cuts_the_same_window_as_the_plain_statement() {
        let q = "\"https://example.com/temperature\"~=\"text-71.*\"";
        let window = PageWindow::offset(20, 40);
        let keyed = build_query(&ContextTarget::Live, &query(q), &window, CountPolicy::Omit, &names(), OrderingReach::Whole).expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-pattern-page-cuts-the-same-window-as-the-plain-statement", keyed.select);
    }

    /// The index branch answers the pattern with its candidates, so its filter
    /// leaves the pattern out, and the full walk keeps it.
    #[test]
    fn the_pattern_candidates_are_rechecked_by_the_term() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\"~=\"text-71.*\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-the-pattern-candidates-are-rechecked-by-the-term", built.select);
    }

    /// A pattern on a sub-attribute has no key, so the page is the plain walk.
    #[test]
    fn a_sub_attribute_pattern_pages_without_the_index() {
        let built = build_query(
            &ContextTarget::Live,
            &query("\"https://example.com/temperature\".\"https://example.com/source\"~=\"^sensor-4[0-9]$\""),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-a-sub-attribute-pattern-pages-without-the-index", built.select);
    }

    /// Each read of an equality or an ordering on an own value takes one
    /// access path whatever is bound, as do the walks beside it and a
    /// disjunction they probe, so the page keeps one generic plan per
    /// connection, and its gated-off branches launch no parallel worker.
    #[test]
    fn an_own_value_equality_or_ordering_page_keeps_one_generic_plan_per_connection() {
        for q in [
            "\"https://example.com/hasTrip\"==\"urn:ngsi-ld:GtfsTrip:1\"",
            "\"https://example.com/speed\">107;\"https://example.com/status\"==\"moving\"",
            "\"https://example.com/hasStop\"==\"urn:ngsi-ld:GtfsStop:1\";\"https://example.com/departureTime\">=\"07:00:00\";\"https://example.com/departureTime\"<\"08:00:00\"",
            "\"https://example.com/status\"==\"fail\";(\"https://example.com/speed\"==1|\"https://example.com/speed\"==2)",
        ] {
            let built = build_query(
                &ContextTarget::Live,
                &query(q),
                &PageWindow::offset(100, 0),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_eq!(built.planning, StatementPlanning::GenericSerial, "{q}");
        }
    }

    /// A pattern, a sub-attribute equality, an existence, a hop whose inner
    /// term is a pattern and a hop only probed take another access path
    /// without their values, as does a `scopeQ` beside an equality, so each
    /// such page is planned with its bound values, and runs serially.
    #[test]
    fn a_keyed_page_whose_values_change_its_reads_is_planned_with_them() {
        let mut scoped = query("\"https://example.com/status\"==\"fail\"");
        scoped.selection.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
        let queries = [
            "\"https://example.com/temperature\"~=\"^text-71.*\"",
            "\"https://example.com/temperature\".\"https://example.com/source\"==\"uncalibrated\"",
            "\"https://example.com/temperature\"",
            "\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}~=\"^x.*\"",
            "\"https://example.com/status\"==\"fail\";(\"https://example.com/speed\"==1|\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\")",
            "\"https://example.com/status\"==\"fail\";\"https://example.com/temperature\"~=\"^text-71.*\"",
        ]
        .map(query)
        .into_iter()
        .chain([scoped]);
        for query in queries {
            let built = build_query(
                &ContextTarget::Live,
                &query,
                &PageWindow::offset(100, 0),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_eq!(
                built.planning,
                StatementPlanning::GatedBranches,
                "{:?}",
                query.selection.q.as_ref().map(CompiledFilter::filter)
            );
        }
    }

    /// The box hits of a geo-query take one access path whatever is bound,
    /// as the reads of an equality do, so a page reading both keeps one
    /// generic plan per connection, and every test of the reference reads it
    /// from a scalar subquery, evaluated once per execution.
    #[test]
    fn an_equality_page_beside_a_geo_query_is_planned_once_per_connection() {
        let beside_geo = built(&failing_within_square(), &first_page(), CountPolicy::Omit);
        assert_eq!(beside_geo.planning, StatementPlanning::GenericSerial);
        assert_eq!(reference_reading(&beside_geo.select), ReferenceReading::Once);
    }

    /// The page of `q` beside the shared geo-query, built over the first
    /// page with no total.
    fn beside_the_square(q: &str) -> EntityQuery {
        built(&filtered(sensors_within_square(), q), &first_page(), CountPolicy::Omit)
    }

    /// A hop takes another access path without its inner term's operand,
    /// beside a geo-query as without one, so the page is planned with its
    /// values and spells the reference into every test. The hop sits in a
    /// disjunction beside a B-tree term, so the hop alone decides.
    #[test]
    fn a_keyed_page_beside_a_geo_query_and_a_hop_keeps_its_bound_values() {
        let page = beside_the_square(
            "\"https://example.com/status\"==\"fail\";(\"https://example.com/speed\"==1|\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\")",
        );
        assert_eq!(page.planning, StatementPlanning::GatedBranches);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
    }

    #[test]
    fn a_keyed_page_beside_a_geo_query_and_a_scope_query_keeps_its_bound_values() {
        let mut query = failing_within_square();
        query.selection.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
        let page = built(&query, &first_page(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::GatedBranches);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
    }

    #[test]
    fn a_keyed_page_beside_a_geo_query_and_a_pattern_keeps_its_bound_values() {
        let page = beside_the_square("\"https://example.com/status\"~=\"^fai.*\"");
        assert_eq!(page.planning, StatementPlanning::GatedBranches);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
    }

    /// The index branch looks each candidate up by key, so it keeps the plain
    /// join of the search row and its filters.
    #[test]
    fn a_keyed_page_beside_attrs_walks_in_identifier_order() {
        let built = build_query(
            &ContextTarget::Live,
            &failing_beside_attrs(&["Sensor"]),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("keyed-page-a-keyed-page-beside-attrs-walks-in-identifier-order", built.select);
    }

    #[test]
    fn a_keyed_page_without_a_type_beside_attrs_walks_the_identifier_index() {
        let built = build_query(
            &ContextTarget::Live,
            &failing_beside_attrs(&[]),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_eq!(built.planning, StatementPlanning::GenericSerial);
        assert_statement_snapshot!("keyed-page-a-keyed-page-without-a-type-beside-attrs-walks-the-identifier-index", built.select);
    }

    /// Every walk tests `attrs` on each Entity it visits behind a fence of its
    /// own, which the planner cannot turn into a semi-join over every `attrs`
    /// row: the short, continued and full walks of `status=="fail"` among the
    /// Sensors beside `attrs`. Without `attrs` the walks have no such fence.
    /// Beside a geo-query the walks probe it, and beside `attrs` as well the
    /// walk of the geo-query's box hits tests `attrs` on each of them too.
    #[test]
    fn a_walk_tests_its_filters_on_each_entity_it_visits() {
        let page = |query: &CompiledEntityQuery| {
            build_query(
                &ContextTarget::Live,
                query,
                &PageWindow::offset(100, 0),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query")
            .select
        };
        let mut typed = failing_beside_attrs(&["Sensor"]);
        typed.selection.attrs = Vec::new();
        let mut geo_beside_attrs = failing_within_square();
        geo_beside_attrs.selection.attrs = vec![iri("temperature")];
        for (index, select) in [
            page(&failing_beside_attrs(&["Sensor"])),
            page(&typed),
            built(&failing_within_square(), &first_page(), CountPolicy::Omit).select,
            built(&geo_beside_attrs, &first_page(), CountPolicy::Omit).select,
        ]
        .into_iter()
        .enumerate()
        {
            assert_statement_snapshot!(format!("keyed-page-a-walk-tests-its-filters-on-each-entity-it-visits-{}", index + 1), select);
        }
    }

    /// The walks test their filters on each Entity they yield, through its
    /// search row and after the walk's `LIMIT`, so the short walk visits its
    /// length of the selection whatever the filters keep.
    #[test]
    fn a_short_walk_visits_its_length_of_the_selection_whatever_its_filters_keep() {
        let sql = build_query(
            &ContextTarget::Live,
            &failing_beside_attrs(&["Sensor"]),
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query")
        .select
        .to_string(PostgresQueryBuilder);
        let tested_after_the_walk =
            r#"AS "walked" INNER JOIN LATERAL (SELECT 1 FROM "entity_search" WHERE "entity_search"."entity_key" = "walked"."entity_key""#;
        // The short, continued and full walks, the walk past the term's
        // hashed candidates, and the sample of them its verdict probes: the
        // term is the page's only keyed term, so nothing leads.
        assert_eq!(sql.matches(tested_after_the_walk).count(), 5);
    }

    /// `scopeQ` reads the scope paths of the search row each walked Entity is
    /// looked up by.
    #[test]
    fn scope_q_beside_a_keyed_term_is_tested_on_each_walked_entity() {
        let mut query = failing_beside_attrs(&["Sensor"]);
        query.selection.attrs = Vec::new();
        query.selection.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
        let built = build_query(
            &ContextTarget::Live,
            &query,
            &PageWindow::offset(100, 0),
            CountPolicy::Omit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert_statement_snapshot!("keyed-page-scope-q-beside-a-keyed-term-is-tested-on-each-walked-entity", built.select);
    }

    /// `q=status=="fail"` beside the shared geo-query.
    fn failing_within_square() -> CompiledEntityQuery {
        filtered(sensors_within_square(), "\"https://example.com/status\"==\"fail\"")
    }

    /// The walks probe the geo-query on each Member they visit. The box hits
    /// of the Sensors are read first, and the page walks the Sensors narrowed
    /// to them, each probed for `q` and the geo-query as the walks probe. The
    /// keyed branch tests the geo-query on each candidate, so no branch reads
    /// the set of every match.
    #[test]
    fn an_uncounted_keyed_page_beside_a_geo_query_walks_the_box_hits() {
        assert_statement_snapshot!(
            "keyed-page-an-uncounted-keyed-page-beside-a-geo-query-walks-the-box-hits",
            built(&failing_within_square(), &first_page(), CountPolicy::Omit).select
        );
    }

    #[test]
    fn a_keyed_page_beside_a_geo_query_without_a_type_walks_every_entity() {
        let mut query = failing_within_square();
        query.selection.selectors = Vec::new();
        assert_statement_snapshot!(
            "keyed-page-a-keyed-page-beside-a-geo-query-without-a-type-walks-every-entity",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    #[test]
    fn attrs_beside_a_keyed_term_and_a_geo_query_are_tested_on_each_walked_member() {
        let mut query = failing_within_square();
        query.selection.attrs = vec![iri("temperature")];
        assert_statement_snapshot!(
            "keyed-page-attrs-beside-a-keyed-term-and-a-geo-query-are-tested-on-each-walked-member",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// A hop's candidates are read whole, so the geo-query's box hits are
    /// read before it and the page has no full walk.
    #[test]
    fn a_hop_beside_a_geo_query_reads_the_geo_box_hits_before_the_hop() {
        let query = filtered(
            sensors_within_square(),
            "\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\"",
        );
        assert_statement_snapshot!(
            "keyed-page-a-hop-beside-a-geo-query-reads-the-geo-box-hits-before-the-hop",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// Clause 6.3.13: the total needs every match, so the geo branch sorts
    /// every box hit within its bound, probes the geo-query on each and
    /// filters it by `q` before it cuts the window, as the keyed branches read
    /// their candidates. The leading keyed read, the geo read and the
    /// trailing keyed read each carry the total.
    #[test]
    fn a_counted_keyed_page_beside_a_geo_query_carries_its_total_on_every_index_branch() {
        let page = built(&failing_within_square(), &first_page(), CountPolicy::Emit);
        assert!(matches!(page.total, EntityTotal::OnPageRows { .. }), "a first page carries the total it can");
        assert_statement_snapshot!(
            "keyed-page-a-counted-keyed-page-beside-a-geo-query-carries-its-total-on-every-index-branch",
            page.select
        );
    }

    #[test]
    fn a_keyed_page_beside_a_geo_query_past_a_cursor_starts_every_branch_past_it() {
        assert_statement_snapshot!(
            "keyed-page-a-keyed-page-beside-a-geo-query-past-a-cursor-starts-every-branch-past-it",
            built(&failing_within_square(), &past_first_sensor(), CountPolicy::Omit).select
        );
    }

    #[test]
    fn a_page_without_a_keyed_term_takes_any_cached_plan() {
        for q in [
            "\"https://example.com/temperature\".\"https://example.com/source\"~=\"^sensor-4[0-9]$\"",
            "\"https://example.com/temperature\"!=1",
        ] {
            let built = build_query(
                &ContextTarget::Live,
                &query(q),
                &PageWindow::offset(100, 0),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_eq!(built.planning, StatementPlanning::Cached, "{q}");
        }
    }

    /// `query` ordered by the own value of `temperature` in `direction`.
    fn by_temperature(mut query: CompiledEntityQuery, direction: OrderingDirection) -> CompiledEntityQuery {
        query.ordering.terms = vec![ordering_term(own_value("https://example.com/temperature"), direction)];
        query
    }

    /// `q=status=="fail"` over the Sensors, ordered by `temperature` in
    /// `direction`.
    fn failing_by_temperature(direction: OrderingDirection) -> CompiledEntityQuery {
        by_temperature(sensors("\"https://example.com/status\"==\"fail\""), direction)
    }

    /// The page statement of `query` over `window`, uncounted.
    fn page_of(query: &CompiledEntityQuery, window: &PageWindow) -> SelectStatement {
        build_query(&ContextTarget::Live, query, window, CountPolicy::Omit, &names(), OrderingReach::Whole)
            .expect("valid entity query")
            .select
    }

    /// Clause 4.23.2 reverses the datatype order for a descending term and
    /// keeps the absent Attribute last, the identifier breaking ties
    /// ascending either way. The walks' gates read the stored occupied
    /// columns, one-time filters under either plan, so the page keeps one
    /// generic plan per connection.
    #[test]
    fn an_ordered_keyed_page_walks_the_carriers_of_its_attribute_in_value_order() {
        for (name, direction) in [("ascending", OrderingDirection::Asc), ("descending", OrderingDirection::Desc)] {
            let built = build_query(
                &ContextTarget::Live,
                &failing_by_temperature(direction),
                &first_hundred(),
                CountPolicy::Omit,
                &names(),
                OrderingReach::Whole,
            )
            .expect("valid entity query");
            assert_eq!(built.planning, StatementPlanning::GenericSerial, "{name}");
            assert_statement_snapshot!(
                format!("keyed-page-an-ordered-keyed-page-walks-the-carriers-of-its-attribute-in-value-order-{name}"),
                built.select
            );
        }
    }

    /// Every branch projects the plain page's sort columns, so the head
    /// statement restates one order whether the walks visit the selection in
    /// value order or, past the short walk, in page order.
    #[test]
    fn an_ordered_keyed_page_restates_the_order_its_page_order_walks_restate() {
        for direction in [OrderingDirection::Asc, OrderingDirection::Desc] {
            let query = failing_by_temperature(direction);
            assert_eq!(
                head_order(&page_of(&query, &first_hundred())),
                head_order(&page_of(&query, &PageWindow::offset(101, 900))),
                "{direction:?}"
            );
        }
    }

    /// A pattern is read through a GIN only after the walks, so nothing reads
    /// before the walks in value order.
    #[test]
    fn an_ordered_keyed_page_without_a_leading_read_walks_first() {
        let query = by_temperature(sensors("\"https://example.com/status\"~=\"fai.*\""), OrderingDirection::Asc);
        let select = page_of(&query, &first_hundred());
        let sql = select.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("\"entries\""), "{sql}");
        assert_statement_snapshot!("keyed-page-an-ordered-keyed-page-without-a-leading-read-walks-first", select);
    }

    /// A page needing 2 101 matches cannot fill within the short walk's
    /// 1 000 Entities, so its walks visit none in page order and nothing
    /// walks on.
    #[test]
    fn an_ordered_keyed_page_deeper_than_the_short_walk_walks_in_page_order() {
        assert_statement_snapshot!(
            "keyed-page-an-ordered-keyed-page-deeper-than-the-short-walk-walks-in-page-order",
            page_of(&failing_by_temperature(OrderingDirection::Asc), &PageWindow::offset(101, 2000))
        );
    }

    /// Clause 6.3.13: the index branches read every candidate before they cut
    /// the window, so their rows carry the total, the walks' rows a null one,
    /// and every branch names its step. An order changes no match, so the
    /// count run when the page carries none is the unordered page's.
    #[test]
    fn a_counted_ordered_keyed_page_carries_its_total_on_its_index_branches() {
        let counted = |query: &CompiledEntityQuery| {
            build_query(&ContextTarget::Live, query, &first_hundred(), CountPolicy::Emit, &names(), OrderingReach::Whole).expect("valid entity query")
        };
        let ordered = counted(&failing_by_temperature(OrderingDirection::Asc));
        let unordered = counted(&sensors("\"https://example.com/status\"==\"fail\""));
        let ordered_sql = ordered.select.to_string(PostgresQueryBuilder);
        let unordered_sql = unordered.select.to_string(PostgresQueryBuilder);
        for column in ["COUNT(*) OVER ()", "AS \"gated_step\""] {
            assert_eq!(ordered_sql.matches(column).count(), unordered_sql.matches(column).count(), "{column}");
        }
        assert!(!ordered_sql.contains("\"continued_walk\""), "{ordered_sql}");
        assert_statement_snapshot!(
            "keyed-page-a-counted-ordered-keyed-page-carries-its-total-on-its-index-branches-1",
            ordered.select
        );
        let (
            EntityTotal::OnPageRows { uncounted: ordered_total, .. },
            EntityTotal::OnPageRows {
                uncounted: unordered_total, ..
            },
        ) = (ordered.total, unordered.total)
        else {
            panic!("a counted first keyed page carries its total when an index branch answers");
        };
        assert_statement_snapshot!(
            "keyed-page-a-counted-ordered-keyed-page-carries-its-total-on-its-index-branches-2",
            ordered_total.count
        );
        let counts = |total: TotalCount| {
            (
                total.count,
                total.walked.map(|walked| (walked.select, walked.after)),
                total.tripped.map(|tripped| (tripped.holders, tripped.every_reading)),
            )
        };
        assert_eq!(counts(ordered_total), counts(unordered_total));
    }

    /// `q=status~="mov.*"` over the Sensors.
    fn moving_sensors() -> CompiledEntityQuery {
        sensors("\"https://example.com/status\"~=\"mov.*\"")
    }

    /// The branch that walks the members past the hashed candidates `cte`
    /// stores, from its membership test to its alias.
    fn hashed_branch<'s>(sql: &'s str, cte: &str) -> &'s str {
        let membership = format!("(\"selected\".\"entity_key\" IN (SELECT \"entity_key\" FROM \"{cte}\")) IS TRUE");
        let start = sql.find(&membership).expect("a walk past the hashed candidates");
        let end = start + sql[start..].find("AS \"indexed\"").expect("the branch's alias");
        &sql[start..end]
    }

    /// The pattern is read only after the walks. Its read stores the verdict
    /// beside its count, weighed on a sample of the first 64 candidates
    /// looked up among the Sensors and probed as the walk probes, and of its
    /// two branches the walk tests each member
    /// against one hash of the candidates, probes no other term, since the
    /// pattern is the only one, and opens on the verdict that walks, the
    /// sorted cut on the one that sorts, each once the bound held.
    #[test]
    fn a_pattern_read_after_the_walks_walks_the_members_past_its_hashed_candidates() {
        let sql = page_of(&moving_sensors(), &first_hundred()).to_string(PostgresQueryBuilder);
        assert_eq!(sql.matches("\"candidates_cut\" AS").count(), 1, "{sql}");
        assert_eq!(
            sql.matches("(\"selected\".\"entity_key\" IN (SELECT \"entity_key\" FROM \"candidates\")) IS TRUE")
                .count(),
            1,
            "{sql}"
        );
        assert!(!hashed_branch(&sql, "candidates").contains('~'), "{sql}");
        assert_eq!(
            sql.matches("\"selected\".\"entity_key\" = ANY(ARRAY (SELECT \"entity_key\" FROM \"candidates\" LIMIT 64))")
                .count(),
            1,
            "{sql}"
        );
        let bound = "CASE WHEN ((SELECT \"counted\" FROM \"candidates_count\") > 10000) THEN FALSE ELSE";
        assert_eq!(
            sql.matches(&format!("{bound} (SELECT \"walks\" FROM \"candidates_cut\") END")).count(),
            1,
            "{sql}"
        );
        assert_eq!(
            sql.matches(&format!("{bound} (SELECT NOT \"walks\" FROM \"candidates_cut\") END")).count(),
            1,
            "{sql}"
        );
    }

    /// The box hits are read first and walked as an array, as the geo read
    /// always walks them; the pattern's read, second, chooses its cut, and
    /// its walk probes the geo-query on each member among its candidates and
    /// leaves the pattern out.
    #[test]
    fn a_geo_page_beside_a_rare_pattern_walks_the_members_past_its_hashed_candidates() {
        let select = beside_the_square("\"https://example.com/status\"~=\"^fai.*\"").select;
        let sql = select.to_string(PostgresQueryBuilder);
        assert!(sql.contains("= ANY(ARRAY (SELECT \"entity_key\" FROM \"candidates\"))"), "{sql}");
        assert!(!sql.contains("\"candidates_cut\" AS"), "{sql}");
        assert_eq!(sql.matches("\"candidates_2_cut\" AS").count(), 1, "{sql}");
        let walked = hashed_branch(&sql, "candidates_2");
        assert!(walked.contains("\"geo_default\""), "{walked}");
        assert!(!walked.contains('~'), "{walked}");
        assert_statement_snapshot!(
            "keyed-page-a-geo-page-beside-a-rare-pattern-walks-the-members-past-its-hashed-candidates",
            select
        );
    }

    /// `q=speed>107;status=="moving"` over the Sensors, the conjunction of
    /// two common terms a B-tree yields.
    fn moving_fast_sensors() -> CompiledEntityQuery {
        sensors("\"https://example.com/speed\">107;\"https://example.com/status\"==\"moving\"")
    }

    /// Clause 6.3.13: the counted first page needs every match for its
    /// total, so neither term's read walks past its candidates and nothing
    /// leads.
    #[test]
    fn a_counted_conjunction_has_no_lead() {
        let built = build_query(
            &ContextTarget::Live,
            &moving_fast_sensors(),
            &first_hundred(),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert!(matches!(built.total, EntityTotal::OnPageRows { .. }), "a first page carries the total it can");
        let sql = built.select.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_cut\""), "{sql}");
        assert!(!sql.contains("_settled\""), "{sql}");
        assert!(!sql.contains("FROM \"candidates\")) IS TRUE"), "{sql}");
        assert!(!sql.contains("FROM \"candidates_2\")) IS TRUE"), "{sql}");
    }

    /// A pattern is read only after the walks, so when it is the first keyed
    /// term nothing leads, though the B-tree term after it still chooses its
    /// cut after the walks.
    #[test]
    fn a_pattern_first_term_has_no_lead() {
        let query = sensors("\"https://example.com/hasTrip\"~=\"urn:ngsi-ld:GtfsTrip:3.*\";\"https://example.com/speed\">107");
        let sql = page_of(&query, &first_hundred()).to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_settled\""), "{sql}");
        assert!(!sql.contains("THEN FALSE WHEN"), "{sql}");
        assert_eq!(sql.matches("\"candidates_2_cut\" AS").count(), 1, "{sql}");
    }

    /// Clause 6.3.13: a first page whose rows carry the total needs every
    /// match, so its trailing read keeps the one sorted cut, which counts
    /// the total over its candidates, and stores no verdict.
    #[test]
    fn a_counted_page_keeps_the_sorted_cut_and_its_total() {
        let built = build_query(
            &ContextTarget::Live,
            &moving_sensors(),
            &first_hundred(),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert!(matches!(built.total, EntityTotal::OnPageRows { .. }), "a first page carries the total it can");
        let sql = built.select.to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_cut\""), "{sql}");
        assert!(!sql.contains(") IS TRUE) ORDER BY \"sort_0\""), "{sql}");
        assert_eq!(sql.matches("COUNT(*) OVER ()").count(), 1, "{sql}");
        assert!(sql.contains("\"candidates_count\") <= 10000"), "{sql}");
    }

    /// Clause 5.5.9: past a cursor the total is a count of its own, so the
    /// rows carry none and the trailing read chooses its cut, the walk
    /// starting past the cursor's identifier as the full walk does.
    #[test]
    fn a_page_past_a_cursor_walks_past_the_hashed_candidates_from_the_cursor() {
        let built = build_query(
            &ContextTarget::Live,
            &moving_sensors(),
            &PageWindow::after(101, "urn:ngsi-ld:Sensor:001".parse().expect("valid URI")),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query");
        assert!(matches!(built.total, EntityTotal::Counted(_)), "past a cursor the total is its own count");
        let sql = built.select.to_string(PostgresQueryBuilder);
        let walked = hashed_branch(&sql, "candidates");
        let selection = &walked[..walked.find("ORDER BY").expect("the walk's order")];
        assert!(selection.contains("\"selected\".\"id\" > 'urn:ngsi-ld:Sensor:001'"), "{selection}");
        assert_statement_snapshot!("keyed-page-a-page-past-a-cursor-walks-past-the-hashed-candidates-from-the-cursor", built.select);
    }

    /// The walk visits members until it has every match the window reaches,
    /// so the verdict charges each member for all of them: 101 for the first
    /// page and its lookahead, 2 101 past an offset of 2 000, at 9 each. The
    /// deeper walk cuts the offset outside.
    #[test]
    fn an_offset_page_weighs_the_walk_by_every_match_it_skips() {
        for (offset, weight) in [(0, 909_u64), (2000, 18_909)] {
            let select = page_of(&moving_sensors(), &PageWindow::offset(101, offset));
            let (_, values) = select.build(PostgresQueryBuilder);
            assert!(values.0.contains(&Value::BigUnsigned(Some(weight))), "{offset}: {values:?}");
            let sql = select.to_string(PostgresQueryBuilder);
            assert!(
                hashed_branch(&sql, "candidates").ends_with(&format!("LIMIT 101 OFFSET {offset}) ")),
                "{offset}: {sql}"
            );
        }
    }

    /// Page order under an `orderBy` is the clause 4.23.2 sort key, which no
    /// index yields, so the walk cannot keep it.
    #[test]
    fn an_ordered_page_keeps_the_sorted_cut() {
        let sql = page_of(&by_temperature(moving_sensors(), OrderingDirection::Asc), &first_hundred()).to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_cut\""), "{sql}");
    }

    /// No census counts a selection naming no type, so no verdict can weigh
    /// the walk.
    #[test]
    fn a_page_without_a_type_keeps_the_sorted_cut() {
        let sql = page_of(&query("\"https://example.com/status\"~=\"mov.*\""), &first_hundred()).to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_cut\""), "{sql}");
    }

    /// A hop's candidates are read whole, so no count stands beside them to
    /// weigh.
    #[test]
    fn a_hop_keeps_its_whole_read() {
        let sql = page_of(
            &sensors("\"https://example.com/hasTrip\"{\"https://example.com/temperature\"}==\"x\""),
            &first_hundred(),
        )
        .to_string(PostgresQueryBuilder);
        assert!(!sql.contains("_cut\""), "{sql}");
    }

    /// The walks read the membership of the Sensors and probe each carrier
    /// for `q` and the geo-query, whose box hits are read first after the
    /// walks.
    #[test]
    fn an_ordered_keyed_page_beside_a_geo_query_walks_its_members_in_value_order() {
        let query = by_temperature(failing_within_square(), OrderingDirection::Asc);
        assert_statement_snapshot!(
            "keyed-page-an-ordered-keyed-page-beside-a-geo-query-walks-its-members-in-value-order",
            built(&query, &first_hundred(), CountPolicy::Omit).select
        );
    }
}
