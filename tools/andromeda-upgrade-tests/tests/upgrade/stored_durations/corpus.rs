//! The duration texts a sealed release can have stored, written by the writer
//! it stored them with.
//!
//! Every sealed release read a duration into six `f32` components through
//! `iso8601-duration` 0.2.0, refusing a non-finite component, and stored its
//! `Display`: `P`, then each component above zero with its designator, a `T`
//! before the first of the hours, minutes and seconds, and `PT0S` for zero. A
//! component is written by Rust's `Display` of `f32`, the shortest decimal
//! that reads back as the same value, never with an exponent: up to 39 digits
//! before the full stop and up to 45 after it. The corpus draws its texts from
//! the components a client could have sent, the elapsed times the broker
//! itself wrote, and texts a client wrote as they were read back.

use iso8601_duration::Duration;
use std::collections::BTreeSet;

/// The number of distinct texts the corpus holds.
pub(crate) const CORPUS_SIZE: usize = 1_000_000;

/// The xorshift seed: a fixed one, so every run rehearses the same corpus.
const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// The texts the conversion table holds, which the corpus holds too.
pub(crate) const TABLE_TEXTS: [&str; 13] = [
    "P1.5DT2H",
    "P1.5M2D",
    "P0.1Y",
    "P0.1Y0.9M",
    "P0.55M0.75D",
    "P16777216D",
    "PT1.2345679S",
    "PT0.0000005S",
    "PT0.00000049S",
    "PT0S",
    "P178956970Y",
    "P340282350000000000000000000000000000000D",
    "P0.25DT1H",
];

/// The values the bounds of a held duration sit at or near, as the decimal
/// texts `f32` reads them from: 2^31 months or days, 2^31 months as years,
/// and 2^63 microseconds as hours, minutes and seconds.
const BOUNDS: [&str; 5] = [
    "2147483648",
    "178956970.66666666",
    "2562047788.0153456",
    "153722867280.91207",
    "9223372036854.775808",
];

/// The denominators whose fractions carry to whole days or microseconds: a
/// month is 30 days, a day 24 hours, 1,440 minutes or 86,400 seconds.
const CARRY_DENOMINATORS: [u64; 6] = [30, 24, 60, 1_440, 3_600, 86_400];

/// The characters a client text is drawn from, every one a character the
/// sealed readers let through to the component reader.
const CLIENT_DESIGNATORS: [char; 8] = ['Y', 'M', 'W', 'D', 'T', 'H', 'M', 'S'];

/// A xorshift generator.
struct Xorshift(u64);

impl Xorshift {
    /// The next 64 random bits.
    const fn next(&mut self) -> u64 {
        let mut bits = self.0;
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        self.0 = bits;
        bits
    }

    /// A number below `bound`, which is not zero.
    const fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// A small number below `bound`, which is not zero.
    fn small(&mut self, bound: u32) -> u32 {
        u32::try_from(self.below(u64::from(bound))).unwrap_or_default()
    }

    /// Whether a draw with one chance in `odds` comes up.
    const fn one_in(&mut self, odds: u64) -> bool {
        self.below(odds) == 0
    }

    /// An element of `items`, which is not empty.
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let index = usize::try_from(self.next()).unwrap_or_default() % items.len();
        items[index]
    }
}

/// The `f32` a decimal text reads as.
fn read(text: &str) -> f32 {
    text.parse().unwrap_or_default()
}

/// The text the sealed writer stored for the components `year`, `month`,
/// `day`, `hour`, `minute` and `second`.
fn stored([year, month, day, hour, minute, second]: [f32; 6]) -> String {
    let duration = Duration::new(year, month, day, hour, minute, second);
    if [year, month, day, hour, minute, second].iter().all(|component| *component == 0.0) {
        "PT0S".to_owned()
    } else {
        duration.to_string()
    }
}

/// One component value drawn from the families a stored element came from.
fn component(random: &mut Xorshift) -> f32 {
    match random.below(7) {
        0 => loop {
            let candidate = f32::from_bits(u32::try_from(random.next() >> 33).unwrap_or_default());
            if candidate.is_finite() {
                break candidate;
            }
        },
        1 => {
            let digits = random.small(11);
            read(&random.below(10_u64.pow(digits) + 1).to_string())
        }
        2 => {
            let digits = random.small(9) + 1;
            read(&format!("{}e-{}", random.below(10_u64.pow(digits)), random.small(13)))
        }
        3 => {
            let whole = random.below(1_000_000);
            read(&match random.below(3) {
                0 => format!("{whole}.5"),
                1 => format!("{whole}.{}", random.pick(&["25", "5", "75"])),
                _ => format!("{whole}.{:03}", random.below(1_000)),
            })
        }
        4 => {
            let denominator = random.pick(&CARRY_DENOMINATORS);
            read(&random.below(denominator * 10).to_string()) / read(&denominator.to_string())
        }
        5 => {
            let bound = read(random.pick(&BOUNDS)).to_bits();
            f32::from_bits((bound + random.small(9)).saturating_sub(4))
        }
        _ => 0.0,
    }
}

/// The text of components drawn for a random subset of the six elements.
fn drawn_components(random: &mut Xorshift) -> String {
    let subset = random.below(63) + 1;
    let mut components = [0.0; 6];
    for (index, slot) in components.iter_mut().enumerate() {
        if subset >> index & 1 == 1 {
            *slot = component(random);
        }
    }
    stored(components)
}

/// A whole number as the `f32` the sealed writer held an elapsed time's
/// component as: folded in from its 16-bit digits, each exact in `f32`.
fn whole_component(value: u64) -> f32 {
    value
        .to_be_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0.0, |held: f32, digit| held.mul_add(65_536.0, f32::from(u16::from_be_bytes(*digit))))
}

/// The text the sealed writer stored for an elapsed time it held itself, a
/// capped Snapshot lifetime: days, hours, minutes and seconds carrying the
/// milliseconds.
fn elapsed_time(random: &mut Xorshift) -> String {
    let day_bits = random.pick(&[7_u32, 24, 32]);
    let days = random.below(1_u64 << day_bits);
    let seconds = whole_component(random.below(60)) + whole_component(random.below(1_000)) / 1_000.0;
    stored([
        0.0,
        0.0,
        whole_component(days),
        whole_component(random.below(24)),
        whole_component(random.below(60)),
        seconds,
    ])
}

/// The text a client sent, as the sealed reader read it and the writer wrote
/// it back, or `None` where the reader refused it.
fn client_text(random: &mut Xorshift) -> Option<String> {
    let mut text = "P".to_owned();
    for _ in 0..=random.below(5) {
        let digits = random.small(7) + 1;
        text.push_str(&random.below(10_u64.pow(digits)).to_string());
        if random.one_in(3) {
            text.push(random.pick(&['.', ',']));
            text.push_str(&random.below(10_000).to_string());
        }
        text.push(random.pick(&CLIENT_DESIGNATORS));
    }
    let read = Duration::parse(&text).ok()?;
    let components = [read.year, read.month, read.day, read.hour, read.minute, read.second];
    components.iter().all(|component| component.is_finite()).then(|| stored(components))
}

/// The corpus: [`CORPUS_SIZE`] distinct stored texts, in ascending order.
pub(crate) fn stored_texts() -> Vec<String> {
    let mut random = Xorshift(SEED);
    let mut texts: BTreeSet<String> = TABLE_TEXTS.iter().map(|text| (*text).to_owned()).collect();
    while texts.len() < CORPUS_SIZE {
        let text = match random.below(10) {
            0 => Some(elapsed_time(&mut random)),
            1 => client_text(&mut random),
            _ => Some(drawn_components(&mut random)),
        };
        texts.extend(text);
    }
    texts.into_iter().collect()
}
