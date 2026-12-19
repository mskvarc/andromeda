//! A keyed q pages an ordering in the comparison order, ties by identifier and entities lacking the attribute last.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use chrono::Utc;
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{AttributeName, DateTime, Entity, EntityId, EntityTypeName, Input, NgsiLdMediaType, Value},
    query::{
        Locality,
        ordering::{self, builders::EntityOrderingBuilder},
        q::{self, builders::QueryBuilder},
    },
};
use std::cmp::Ordering;
use strum::{EnumIter, IntoEnumIterator};

/// How many Meters each test creates.
const METERS: usize = 18;

/// The page size of every query: a page past the first needs more matches than one page holds.
const PAGE: usize = 3;

/// The `state` of each Meter, in identifier order: matches and non-matches alternate through the values of every
/// test, and the Meters without the ordered Attribute hold both.
const STATES: [State; METERS] = [
    State::On,
    State::Off,
    State::On,
    State::On,
    State::Unset,
    State::On,
    State::On,
    State::Off,
    State::On,
    State::Unset,
    State::On,
    State::On,
    State::Off,
    State::On,
    State::Unset,
    State::On,
    State::On,
    State::Off,
];

/// The names one test creates and queries under. Each carries the test's token, so every instance of the ordered
/// Attribute in the tenant is one the test wrote, holding only the kinds of value the test chose.
struct Vocabulary {
    /// The type of every Meter.
    meter: EntityTypeName,
    /// The Attribute every `q` term reads.
    state: AttributeName,
    /// The Attribute every query orders by.
    reading: AttributeName,
}

impl Vocabulary {
    /// The names of `namespace`.
    fn of(namespace: &Namespace) -> Result<Vocabulary> {
        Ok(Vocabulary {
            meter: namespace.entity_type("Meter")?,
            state: namespace.attribute("state")?,
            reading: namespace.attribute("reading")?,
        })
    }
}

/// The `state` a Meter holds.
#[derive(Debug, Clone, Copy)]
enum State {
    /// The String "on".
    On,
    /// The String "off".
    Off,
    /// No `state` at all.
    Unset,
}

impl State {
    /// The value of `state`; `None` when the Meter has none.
    const fn value(self) -> Option<&'static str> {
        match self {
            Self::On => Some("on"),
            Self::Off => Some("off"),
            Self::Unset => None,
        }
    }
}

/// A keyed `q` term on `state`, one an index answers.
#[derive(Debug, Clone, Copy, EnumIter)]
enum Term {
    /// `state=="on"`.
    Equality,
    /// `state~=^on`.
    Pattern,
    /// `state`.
    Existence,
}

impl Term {
    /// The term over the Attribute `state`.
    fn query(self, state: &AttributeName) -> QueryBuilder {
        let path = q::attr(state.as_str());
        match self {
            Self::Equality => path.eq("on"),
            Self::Pattern => path.matches("^on"),
            Self::Existence => path.exists(),
        }
    }

    /// Whether the term holds a Meter whose `state` is `state`: the equality and the pattern hold "on" alone, since
    /// "off" does not start with "on", and the existence term holds every value.
    const fn selects(self, state: State) -> bool {
        match (self, state) {
            (Self::Equality | Self::Pattern, State::On) | (Self::Existence, State::On | State::Off) => true,
            (Self::Equality | Self::Pattern, State::Off | State::Unset) | (Self::Existence, State::Unset) => false,
        }
    }
}

/// The direction of the ordering term.
#[derive(Debug, Clone, Copy, EnumIter)]
enum Direction {
    /// No direction written, which clause 4.23.3 makes ascending.
    Ascending,
    /// `;desc`.
    Descending,
}

impl Direction {
    /// The ordering by `reading` in this direction.
    fn ordering(self, reading: &AttributeName) -> EntityOrderingBuilder {
        match self {
            Self::Ascending => ordering::by(reading.as_str()),
            Self::Descending => ordering::descending(reading.as_str()),
        }
    }

    /// The ascending comparison `ascending` turned to this direction.
    const fn orient(self, ascending: Ordering) -> Ordering {
        match self {
            Self::Ascending => ascending,
            Self::Descending => ascending.reverse(),
        }
    }
}

/// What a Meter holds as the Attribute the queries order by.
#[derive(Debug, Clone, Copy)]
enum Held {
    /// A Number.
    Number(i64),
    /// A String.
    Text(&'static str),
    /// A `DateTime`, written as a value typed `DateTime` (clause 4.6.3).
    Instant(DateTime),
    /// Nothing: the Meter has no such Attribute.
    Absent,
}

impl Held {
    /// The value the Meter is written with; `None` when it has no such Attribute.
    fn value(self) -> Option<Value> {
        match self {
            Self::Number(number) => Some(Value::from(number)),
            Self::Text(text) => Some(Value::from(text)),
            Self::Instant(instant) => Some(Value::from(instant)),
            Self::Absent => None,
        }
    }

    /// The rank of the value ascending; `None` when the Meter has no such Attribute.
    fn rank(self) -> Option<Rank> {
        match self {
            Self::Number(number) => Some(Rank::Number(number)),
            Self::Text(text) => Some(Rank::Text(text)),
            Self::Instant(instant) => Some(Rank::Instant(chrono::DateTime::from(instant))),
            Self::Absent => None,
        }
    }
}

/// A value of the ordered Attribute as clause 4.23.2 ranks it ascending. The variants follow its comparison order
/// (Numbers, Strings, Object, Array, Boolean, Time, Date, `DateTime`), so the derived order compares the datatype first
/// and the value within it second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// A Number, by its value.
    Number(i64),
    /// A String, by its bytes: the tests write lowercase ASCII letters and digits, whose ICU root order (clause 4.23.1)
    /// is their byte order.
    Text(&'static str),
    /// A `DateTime`, by its instant, whatever the spelling.
    Instant(chrono::DateTime<Utc>),
}

/// A Meter the test creates.
#[derive(Debug)]
struct Created {
    /// Its identifier, which breaks ties.
    id: EntityId,
    /// Its `state`.
    state: State,
    /// What it holds as the ordered Attribute.
    held: Held,
}

impl Created {
    /// The Meter as the test writes it.
    fn entity(&self, vocabulary: &Vocabulary) -> Result<Entity<Input>> {
        let meter = Entity::builder().id(self.id.clone()).entity_type(vocabulary.meter.clone());
        let meter = match self.state.value() {
            Some(text) => meter.property(vocabulary.state.as_str(), text),
            None => meter,
        };
        let meter = match self.held.value() {
            Some(value) => meter.property(vocabulary.reading.as_str(), value),
            None => meter,
        };
        Ok(meter.build()?)
    }
}

/// The order of two Meters under `direction`.
///
/// Clause 4.23.2 compares the datatypes first, then the values within one datatype, and a descending term reverses
/// both. It ranks "Attribute does not exist" last and leaves ties open: a Meter without the Attribute stays last in
/// both directions, and ties break by identifier ascending in both.
fn compare(direction: Direction, left: &Created, right: &Created) -> Ordering {
    let by_value = match (left.held.rank(), right.held.rank()) {
        (Some(first), Some(second)) => direction.orient(first.cmp(&second)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    by_value.then_with(|| left.id.as_str().cmp(right.id.as_str()))
}

/// The identifiers of `selected` in the order a query ordering them in `direction` answers them.
fn ordered(selected: &[&Created], direction: Direction) -> Vec<EntityId> {
    let mut sorted = selected.to_vec();
    sorted.sort_by(|left, right| compare(direction, left, right));
    sorted.into_iter().map(|meter| meter.id.clone()).collect()
}

/// The offsets every query pages at, over `total` matches whose first `valued` hold the ordered Attribute: the first
/// page, one a page and one past the start, three across the last values and the matches without the Attribute, the
/// last match alone, and one past the end.
const fn offsets(valued: usize, total: usize) -> [usize; 7] {
    [
        0,
        PAGE + 1,
        valued.saturating_sub(2),
        valued.saturating_sub(1),
        valued,
        total.saturating_sub(1),
        total + 1,
    ]
}

/// The page `order` holds at `offset`.
fn window(order: &[EntityId], offset: usize) -> &[EntityId] {
    // Table 6.3.10-2 takes an offset past the end as the size of the result set, which selects nothing.
    order.get(offset..order.len().min(offset + PAGE)).unwrap_or_default()
}

/// Creates the Meters whose `state` is [`STATES`] and whose ordered Attribute holds `readings`, in identifier order,
/// and expects every keyed term, in both directions and at every offset [`offsets`] names, asked with `count=true` and
/// without `count`, to answer the page of the order [`compare`] sets over its matches, and the counted request the
/// number of matches as `NGSILD-Results-Count`.
async fn expect_keyed_pages(readings: &[Held; METERS]) -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vocabulary = Vocabulary::of(&namespace)?;
    let created = (1..=METERS)
        .zip(STATES.into_iter().zip(readings.iter().copied()))
        .map(|(number, (state, held))| -> Result<Created> {
            Ok(Created {
                id: namespace.urn("Meter", format!("{number:02}"))?,
                state,
                held,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let entities = created.iter().map(|meter| meter.entity(&vocabulary)).collect::<Result<Vec<_>>>()?;
    broker.entities().batch_create(&entities).send().await?.done()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for term in Term::iter() {
        let selected: Vec<&Created> = created.iter().filter(|meter| term.selects(meter.state)).collect();
        let valued = selected.iter().filter(|meter| meter.held.rank().is_some()).count();
        let total = u64::try_from(selected.len())?;
        for direction in Direction::iter() {
            let order = ordered(&selected, direction);
            for offset in offsets(valued, selected.len()) {
                for count in [ResultsCount::Include, ResultsCount::Unspecified] {
                    let page = json
                        .entities()
                        .query()
                        .entity_type(&vocabulary.meter)
                        .q(term.query(&vocabulary.state))
                        .ordering(direction.ordering(&vocabulary.reading))
                        .limit(u32::try_from(PAGE)?)
                        .offset(u32::try_from(offset)?)
                        .count(count)
                        .locality(Locality::Local)
                        .send()
                        .await?;
                    match count {
                        ResultsCount::Include => {
                            expect_that!(page.total(), some(eq(total)), "{term:?} {direction:?} {count:?} at offset {offset}");
                        }
                        ResultsCount::Unspecified | ResultsCount::Exclude => {}
                    }
                    expect_that!(
                        page.items(),
                        ids_in_order(window(&order, offset)),
                        "{term:?} {direction:?} {count:?} at offset {offset}"
                    );
                }
            }
        }
    }
    Ok(())
}

/// The `DateTime` `text` as a held value.
fn instant(text: &str) -> Result<Held> {
    Ok(Held::Instant(text.parse()?))
}

/// Pins: over 18 Meters of the test's own type, 13 holding a Number as `reading` with ties among them and the others
/// none, and each holding the `state` "on", "off" or none, Query Entities with each of q `state=="on"`, q `state~=^on`
/// and q `state`, `orderBy=reading` or `orderBy=reading;desc`, limit 3 and offsets at the first page, inside the
/// values, across the last values and the matches without `reading`, at the last match and past the end, each sent
/// with `count=true` and without `count`, answers each page of the matches in value order, ties in identifier order
/// and the matches without `reading` last in both directions, counted or not, and the counted request the number of
/// matches as `NGSILD-Results-Count`
/// Clause: 4.9, 4.23.1, 4.23.2, 5.5.9, 6.3.10, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_ord_0018_a_keyed_q_pages_a_number_ordering_ties_by_identifier_and_entities_lacking_the_attribute_last() -> Result<()> {
    let readings = [
        Held::Number(30),
        Held::Number(10),
        Held::Number(100),
        Held::Absent,
        Held::Number(20),
        Held::Number(9),
        Held::Number(30),
        Held::Absent,
        Held::Number(-5),
        Held::Number(30),
        Held::Number(20),
        Held::Absent,
        Held::Number(9),
        Held::Number(10),
        Held::Absent,
        Held::Number(30),
        Held::Absent,
        Held::Number(100),
    ];
    expect_keyed_pages(&readings).await
}

/// Pins: over the same Meters with a `reading` typed `DateTime` in place of each Number, four of them holding one
/// instant that one spells with a zero fraction, the same queries, counted and uncounted, answer each page of the
/// matches in instant order, ties in identifier order and the matches without `reading` last in both directions, and
/// the counted ones the number of matches as `NGSILD-Results-Count`
/// Clause: 4.6.3, 4.9, 4.23.1, 4.23.2, 5.5.9, 6.3.10, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_ord_0019_a_keyed_q_pages_a_date_time_ordering_by_instant_whatever_its_spelling() -> Result<()> {
    let readings = [
        instant("2026-03-01T10:00:00Z")?,
        instant("2026-03-01T08:00:00Z")?,
        instant("2026-03-02T00:00:00Z")?,
        Held::Absent,
        instant("2026-03-01T09:00:00Z")?,
        instant("2026-02-28T23:59:59Z")?,
        instant("2026-03-01T10:00:00.000Z")?,
        Held::Absent,
        instant("2025-12-31T23:59:59.5Z")?,
        instant("2026-03-01T10:00:00Z")?,
        instant("2026-03-01T09:00:00Z")?,
        Held::Absent,
        instant("2026-02-28T23:59:59Z")?,
        instant("2026-03-01T08:00:00Z")?,
        Held::Absent,
        instant("2026-03-01T10:00:00Z")?,
        Held::Absent,
        instant("2026-03-02T00:00:00Z")?,
    ];
    expect_keyed_pages(&readings).await
}

/// Pins: over the same Meters with the String "5" as the `reading` of one match in place of its Number, the same
/// queries, counted and uncounted, answer ascending the Numbers in value order, then the String, then the matches
/// without `reading`, and descending the String, then the Numbers in reverse value order, then the matches without
/// `reading`, and the counted ones the number of matches as `NGSILD-Results-Count`; clause 4.23.2 ranks every Number
/// before every String, whatever the String spells
/// Clause: 4.9, 4.23.2, 5.5.9, 6.3.10, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_ord_0020_a_keyed_q_pages_a_string_among_numbers_after_them_ascending_and_before_them_descending() -> Result<()> {
    let readings = [
        Held::Number(30),
        Held::Number(10),
        Held::Text("5"),
        Held::Absent,
        Held::Number(20),
        Held::Number(9),
        Held::Number(30),
        Held::Absent,
        Held::Number(-5),
        Held::Number(30),
        Held::Number(20),
        Held::Absent,
        Held::Number(9),
        Held::Number(10),
        Held::Absent,
        Held::Number(30),
        Held::Absent,
        Held::Number(100),
    ];
    expect_keyed_pages(&readings).await
}

/// Pins: over the same Meters with a String of lowercase letters as `reading` in place of each Number, one String a
/// prefix of another, the same queries, counted and uncounted, answer each page of the matches in ICU root order, ties
/// in identifier order and the matches without `reading` last in both directions, and the counted ones the number of
/// matches as `NGSILD-Results-Count`
/// Clause: 4.9, 4.23.1, 4.23.2, 5.5.9, 6.3.10, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_ord_0021_a_keyed_q_pages_a_string_ordering_in_icu_root_order() -> Result<()> {
    let readings = [
        Held::Text("lime"),
        Held::Text("cherry"),
        Held::Text("limes"),
        Held::Absent,
        Held::Text("fig"),
        Held::Text("banana"),
        Held::Text("lime"),
        Held::Absent,
        Held::Text("apple"),
        Held::Text("lime"),
        Held::Text("fig"),
        Held::Absent,
        Held::Text("banana"),
        Held::Text("cherry"),
        Held::Absent,
        Held::Text("lime"),
        Held::Absent,
        Held::Text("limes"),
    ];
    expect_keyed_pages(&readings).await
}
