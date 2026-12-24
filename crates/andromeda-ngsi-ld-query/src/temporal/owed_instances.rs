//! What the pages of a `lastN` still owe each Attribute (clauses 5.7.3.4 and 6.3.10).
//!
//! `lastN` counts the instances of each Attribute apart. A page read backwards serves
//! a dense Attribute more of them than a sparse one, so no single number says what is
//! left of both. The request that continues the page lists the Attributes that hold
//! instances past it and haven't had their `lastN`, each with how many it is owed, and
//! is read over those alone.

use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use std::{
    fmt::{Display, Formatter, Result as Written},
    num::NonZeroU32,
    str::FromStr,
};
use thiserror::Error;

/// What separates two entries of a written list. No name and no IRI holds it.
const ENTRY_SEPARATOR: char = '|';

/// What separates the parts of a written entry. No name and no IRI holds it.
const PART_SEPARATOR: char = ' ';

/// How a written entry names the instances without a `datasetId` (clause 4.5.5).
const DEFAULT_DATASET: &str = "@none";

/// Which instances of an Attribute a `lastN` counts together.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CountedInstances {
    /// Those of every dataset, as an evolution merged of several holders counts them.
    EveryDataset,
    /// Those of one dataset, `None` being the instances without a `datasetId`, as an
    /// evolution one broker holds counts them.
    Dataset(Option<Identifier>),
}

/// What is owed of one Attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedAttribute {
    /// The expanded name of the Attribute, or the name a request writes for it.
    pub attribute: AttributeName,
    /// Which of its instances are counted.
    pub counted: CountedInstances,
    /// How many of them are owed.
    pub owed: NonZeroU32,
}

/// The Attributes the pages of a `lastN` still owe instances, at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedInstances(Vec<OwedAttribute>);

impl OwedInstances {
    /// The list of `owed`, or `None` when nothing is.
    #[must_use]
    pub fn of(owed: Vec<OwedAttribute>) -> Option<OwedInstances> {
        (!owed.is_empty()).then_some(OwedInstances(owed))
    }

    /// The most instances any Attribute is owed, which is the `lastN` of the request
    /// for them.
    #[must_use]
    pub fn most(&self) -> NonZeroU32 {
        self.0.iter().map(|entry| entry.owed).max().unwrap_or(NonZeroU32::MIN)
    }

    /// The Attributes, each once.
    #[must_use]
    pub fn attributes(&self) -> Vec<&AttributeName> {
        let mut attributes: Vec<&AttributeName> = Vec::new();
        for OwedAttribute { attribute, .. } in &self.0 {
            if !attributes.contains(&attribute) {
                attributes.push(attribute);
            }
        }
        attributes
    }

    /// The entries of the list.
    #[must_use]
    pub fn entries(&self) -> &[OwedAttribute] {
        &self.0
    }

    /// How many instances of `attribute` in `dataset`, `None` for those without a
    /// `datasetId`, are owed where each dataset is counted apart.
    #[must_use]
    pub fn of_dataset(&self, attribute: &AttributeName, dataset: Option<&Identifier>) -> u32 {
        self.of_attribute(attribute)
            .find(|entry| match &entry.counted {
                CountedInstances::EveryDataset => true,
                CountedInstances::Dataset(counted) => counted.as_ref() == dataset,
            })
            .map_or(0, |entry| entry.owed.get())
    }

    /// How many instances of `attribute` are owed where every dataset is counted
    /// together.
    #[must_use]
    pub fn of_every_dataset(&self, attribute: &AttributeName) -> u32 {
        self.of_attribute(attribute).map(|entry| entry.owed.get()).max().unwrap_or(0)
    }

    /// The entries of `attribute`.
    fn of_attribute(&self, attribute: &AttributeName) -> impl Iterator<Item = &OwedAttribute> {
        self.0.iter().filter(move |entry| entry.attribute == *attribute)
    }

    /// The same list with every Attribute named as `rename` names it.
    ///
    /// # Errors
    ///
    /// Returns the first failure of `rename`.
    pub fn renamed<E>(self, mut rename: impl FnMut(&AttributeName) -> Result<AttributeName, E>) -> Result<OwedInstances, E> {
        self.0
            .into_iter()
            .map(|entry| {
                Ok(OwedAttribute {
                    attribute: rename(&entry.attribute)?,
                    ..entry
                })
            })
            .collect::<Result<_, E>>()
            .map(OwedInstances)
    }
}

// The list is written as one parameter value, which no derive joins.
impl Display for OwedInstances {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Written {
        for (position, OwedAttribute { attribute, counted, owed }) in self.0.iter().enumerate() {
            if position > 0 {
                write!(formatter, "{ENTRY_SEPARATOR}")?;
            }
            write!(formatter, "{owed}{PART_SEPARATOR}{attribute}")?;
            match counted {
                CountedInstances::EveryDataset => {}
                CountedInstances::Dataset(None) => write!(formatter, "{PART_SEPARATOR}{DEFAULT_DATASET}")?,
                CountedInstances::Dataset(Some(dataset)) => write!(formatter, "{PART_SEPARATOR}{dataset}")?,
            }
        }
        Ok(())
    }
}

/// A value that lists no owed instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("expected a list of positive counts, each before the name of an attribute and maybe a datasetId")]
pub struct NoOwedInstances;

// The grammar is the one Display writes.
impl FromStr for OwedInstances {
    type Err = NoOwedInstances;

    fn from_str(written: &str) -> Result<OwedInstances, NoOwedInstances> {
        written.split(ENTRY_SEPARATOR).map(owed_attribute).collect::<Result<_, _>>().map(OwedInstances)
    }
}

/// The entry `written` spells.
fn owed_attribute(written: &str) -> Result<OwedAttribute, NoOwedInstances> {
    let mut parts = written.split(PART_SEPARATOR);
    let (Some(owed), Some(attribute), dataset, None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(NoOwedInstances);
    };
    Ok(OwedAttribute {
        attribute: attribute.parse().map_err(|_| NoOwedInstances)?,
        counted: match dataset {
            None => CountedInstances::EveryDataset,
            Some(DEFAULT_DATASET) => CountedInstances::Dataset(None),
            Some(dataset) => CountedInstances::Dataset(Some(dataset.parse().map_err(|_| NoOwedInstances)?)),
        },
        owed: owed.parse().map_err(|_| NoOwedInstances)?,
    })
}

#[cfg(test)]
mod tests {
    use crate::temporal::owed_instances::{CountedInstances, NoOwedInstances, OwedInstances};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use pretty_assertions::assert_eq;

    fn named(name: &str) -> AttributeName {
        name.parse().expect("a valid attribute name")
    }

    fn dataset() -> Identifier {
        "urn:ngsi-ld:Dataset:a".parse().expect("a valid identifier")
    }

    fn owed() -> OwedInstances {
        "5 speed|15 https://example.com/fuel @none|7 https://example.com/fuel urn:ngsi-ld:Dataset:a"
            .parse()
            .expect("a list of owed instances")
    }

    #[test]
    fn a_list_reads_back_as_it_is_written() {
        assert_eq!(owed().to_string().parse(), Ok(owed()));
        let counted: Vec<CountedInstances> = owed().entries().iter().map(|entry| entry.counted.clone()).collect();
        assert_eq!(
            counted,
            [
                CountedInstances::EveryDataset,
                CountedInstances::Dataset(None),
                CountedInstances::Dataset(Some(dataset())),
            ]
        );
    }

    #[test]
    fn a_value_that_counts_no_attribute_is_refused() {
        for written in ["", "5", "0 speed", "speed 5", "5 speed|", "5 speed @none 3", "-1 speed"] {
            assert_eq!(written.parse::<OwedInstances>(), Err(NoOwedInstances), "{written}");
        }
    }

    /// An attribute the list leaves out is owed nothing, and a count over every
    /// dataset bounds each of them.
    #[test]
    fn an_attribute_is_owed_what_its_entry_counts() {
        let fuel = named("https://example.com/fuel");
        let owed = owed();
        assert_eq!(owed.most().get(), 15);
        assert_eq!(owed.attributes(), [&named("speed"), &fuel]);
        assert_eq!((owed.of_dataset(&fuel, None), owed.of_dataset(&fuel, Some(&dataset()))), (15, 7));
        assert_eq!((owed.of_dataset(&named("speed"), Some(&dataset())), owed.of_every_dataset(&fuel)), (5, 15));
        assert_eq!((owed.of_dataset(&named("load"), None), owed.of_every_dataset(&named("load"))), (0, 0));
        assert_eq!(OwedInstances::of(Vec::new()), None);
    }
}
