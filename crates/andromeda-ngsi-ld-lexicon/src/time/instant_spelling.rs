//! An instant displayed in the one spelling the broker gives every instant,
//! written on the stack first so it reaches its writer as one piece.
//!
//! The spelling is the IETF RFC 3339 form in UTC with the literal `Z`, at the
//! microsecond, with no fraction for a whole second, three digits for a whole
//! millisecond and six otherwise: [`InstantSpelling`] owns it, and
//! [`instant_text`] is its owned form. A year outside `0000` to `9999` carries
//! its sign and at least five characters, as the date formatter writes it.
//!
//! [`instant_text`]: crate::time::rendering::instant_text

use crate::time::resolution::to_microsecond;
use chrono::{
    DateTime,
    SecondsFormat,
    Utc,
    format::{Fixed, Item, Numeric, Pad},
};
use std::fmt;

/// The items of the spelling, in order: the date, the time of day, any
/// fraction (none, three or six digits after the point, as the instant
/// carries them at the microsecond) and the zone designator.
const SPELLING_ITEMS: [Item<'static>; 13] = [
    Item::Numeric(Numeric::Year, Pad::Zero),
    Item::Literal("-"),
    Item::Numeric(Numeric::Month, Pad::Zero),
    Item::Literal("-"),
    Item::Numeric(Numeric::Day, Pad::Zero),
    Item::Literal("T"),
    Item::Numeric(Numeric::Hour, Pad::Zero),
    Item::Literal(":"),
    Item::Numeric(Numeric::Minute, Pad::Zero),
    Item::Literal(":"),
    Item::Numeric(Numeric::Second, Pad::Zero),
    Item::Fixed(Fixed::Nanosecond),
    Item::Literal("Z"),
];

/// The most bytes a spelling takes: a signed year of seven characters, the
/// fifteen characters of the rest of the date and of the time of day, a
/// fraction of seven and the zone designator (thirty bytes at most), with
/// room to spare.
const SPELLING_BYTES: usize = 40;

/// An instant, displayed in the broker's one spelling of instants.
#[derive(Clone, Copy, Debug)]
pub struct InstantSpelling(DateTime<Utc>);

impl InstantSpelling {
    /// The spelling of `instant`, at the microsecond it is stored at.
    #[must_use]
    pub fn of(instant: DateTime<Utc>) -> InstantSpelling {
        InstantSpelling(to_microsecond(instant))
    }
}

// Hand-written: the spelling is written into a buffer on the stack and padded
// to the formatter's width, fill, alignment and precision in one piece, as a
// `String` pads, which no derive expresses. A spelling the buffer has no room
// for is written by the date formatter instead, never truncated.
impl fmt::Display for InstantSpelling {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut spelled = heapless::String::<SPELLING_BYTES>::new();
        let items = self.0.naive_utc().format_with_items(SPELLING_ITEMS.iter());
        match items.write_to(&mut spelled) {
            Ok(()) => formatter.pad(&spelled),
            Err(fmt::Error) => formatter.pad(&self.0.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::time::{
        date_time::NgsiLdDateTime,
        instant_spelling::InstantSpelling,
        resolution::to_microsecond,
        system_instant::SystemInstant,
        value::TimeValue,
    };
    use chrono::{DateTime, NaiveDate, SecondsFormat, TimeZone, Utc};

    /// The spelling the date formatter's RFC 3339 writing gives `instant` at
    /// the microsecond, in UTC with the literal `Z`.
    fn rfc_3339(instant: DateTime<Utc>) -> String {
        to_microsecond(instant).to_rfc3339_opts(SecondsFormat::AutoSi, true)
    }

    /// Every year from before the storable floor to past four digits, every
    /// fraction width, a leap second and the nanoseconds a clock carries are
    /// spelled as the RFC 3339 writing spells them.
    #[test]
    fn every_instant_is_spelled_as_the_rfc_3339_writing_spells_it() {
        let years = [-4713, -1, 0, 1, 26, 999, 1000, 1970, 2024, 9999, 10_000, 262_142];
        let nanos = [0, 500_000_000, 123_000_000, 1_000, 123_456_000, 90_386, 999_999_999, 1_500_000_000];
        let mut spelled = 0;
        for year in years {
            for (month, day) in [(1, 1), (2, 29), (12, 31)] {
                let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
                    continue;
                };
                for nano in nanos {
                    let second = if nano >= 1_000_000_000 { 59 } else { 7 };
                    let Some(time) = date.and_hms_nano_opt(23, 58, second, nano) else {
                        continue;
                    };
                    let instant = time.and_utc();
                    pretty_assertions::assert_eq!(InstantSpelling::of(instant).to_string(), rfc_3339(instant), "{instant:?}");
                    spelled += 1;
                }
            }
        }
        assert!(spelled > 200, "{spelled}");
    }

    /// An instant displays as the `String` of its RFC 3339 spelling does under
    /// every formatter flag: width, fill, alignment and precision.
    #[test]
    fn an_instant_displays_as_its_spelling_under_every_flag() {
        for instant in [
            Utc.with_ymd_and_hms(2024, 6, 15, 12, 30, 0).single(),
            NaiveDate::from_ymd_opt(2024, 6, 15)
                .and_then(|date| date.and_hms_micro_opt(12, 30, 0, 123_000))
                .map(|time| time.and_utc()),
            NaiveDate::from_ymd_opt(2024, 6, 15)
                .and_then(|date| date.and_hms_micro_opt(12, 30, 0, 123_456))
                .map(|time| time.and_utc()),
            NaiveDate::from_ymd_opt(9999, 12, 31)
                .and_then(|date| date.and_hms_micro_opt(23, 59, 59, 999_999))
                .map(|time| time.and_utc()),
        ]
        .into_iter()
        .flatten()
        {
            let spelling = rfc_3339(instant);
            let parsed = spelling.parse::<NgsiLdDateTime>().ok();
            let shown = [
                format!("{}", InstantSpelling::of(instant)),
                format!("{:>30}", InstantSpelling::of(instant)),
                format!("{:<30}", InstantSpelling::of(instant)),
                format!("{:^30}", InstantSpelling::of(instant)),
                format!("{:*>30}", InstantSpelling::of(instant)),
                format!("{:.10}", InstantSpelling::of(instant)),
            ];
            let expected = [
                spelling.clone(),
                format!("{spelling:>30}"),
                format!("{spelling:<30}"),
                format!("{spelling:^30}"),
                format!("{spelling:*>30}"),
                format!("{spelling:.10}"),
            ];
            pretty_assertions::assert_eq!(shown, expected, "{spelling}");
            let carried = parsed.map(|parsed| {
                [
                    format!("{parsed:>30}"),
                    format!("{:>30}", SystemInstant::new(parsed.get())),
                    format!("{:.10}", TimeValue::DateTime(parsed)),
                ]
            });
            assert_eq!(
                carried,
                Some([format!("{spelling:>30}"), format!("{spelling:>30}"), format!("{spelling:.10}")]),
                "{spelling}"
            );
        }
    }
}
