//! The batch of names one resolution asks the dictionary for, and the part of
//! it a minting resolution inserts.

use andromeda_postgresql_stored_values::interned_name::InternedName;
use std::collections::HashSet;

/// The text of every distinct name a read has to ask the dictionary for.
///
/// Sorted, so that two transactions minting overlapping sets of new names take
/// the unique index's conflict waits in the same order and neither can hold what
/// the other is waiting for. Deduplicated, so that one name repeated across an
/// entity's members is asked for and minted once.
pub(crate) fn distinct_text<'a, N: InternedName>(missing: &[&'a N]) -> Vec<&'a str> {
    let mut text: Vec<&'a str> = missing.iter().map(|name| InternedName::as_str(*name)).collect();
    text.sort_unstable();
    text.dedup();
    text
}

/// The names of a batch the dictionary does not hold yet, in the order the
/// batch was sorted into.
///
/// These are the names a minting resolution inserts: a name the dictionary
/// already holds creates nothing, whether or not this process had it cached.
pub(crate) fn names_not_yet_held<'a, N: InternedName>(wanted: &[&'a str], held: &[(N, N::Key)]) -> Vec<&'a str> {
    let held: HashSet<&str> = held.iter().map(|(name, _)| InternedName::as_str(name)).collect();
    wanted.iter().filter(|name| !held.contains(*name)).copied().collect()
}
