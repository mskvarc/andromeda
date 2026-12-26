//! The purges of the same entities as requests that don't hide these from each other (clause
//! 5.6.21.4).
//!
//! What no filter reads can go by a request for each registration, before the rest. What the
//! filters read goes by one, since the first of several would hide the entities from the
//! others. Several are harmless only where whatever the first hides has nothing left of it.

use crate::purge::{source_purge::SourcePurge, turns::PurgeTurn};

/// `purges`, each naming the same entities, as few as they can be sent as.
///
/// # Errors
///
/// Returns them where the filters read what no one request can delete.
pub(super) fn settled(purges: Vec<SourcePurge<'_>>) -> Result<Vec<SourcePurge<'_>>, Vec<SourcePurge<'_>>> {
    let purges = merged(purges);
    if purges.len() < 2 {
        return Ok(purges);
    }
    // clone: the purges are reported as they are where they can't be sent
    let parts = purges.iter().cloned().flat_map(SourcePurge::apart);
    let (last, mut parts): (Vec<_>, Vec<_>) = parts.partition(|part| part.turn() == PurgeTurn::Last);
    let last = merged(last);
    if !hide_nothing_left(&last) {
        return Err(purges);
    }
    parts.extend(last);
    Ok(parts)
}

/// Whether none of `purges` hides an entity it leaves something of to another: each deletes
/// the same of what the filters read, or these ask no more than that one of it is there.
pub(super) fn hide_nothing_left(purges: &[SourcePurge<'_>]) -> bool {
    let mut others = purges.iter();
    let first = others.next();
    let hide_the_same = first.is_none_or(|first| others.all(|other| first.hides_the_same_as(other)));
    hide_the_same || purges.iter().all(|purge| purge.selection.is_filtered_by_presence())
}

/// `purges`, each naming the same entities, with those one request can stand for made one.
fn merged(purges: Vec<SourcePurge<'_>>) -> Vec<SourcePurge<'_>> {
    let mut merged: Vec<SourcePurge<'_>> = Vec::with_capacity(purges.len());
    for purge in purges {
        match merged.iter_mut().find(|known| known.can_absorb(&purge)) {
            Some(known) => known.absorb(purge),
            None => merged.push(purge),
        }
    }
    merged
}
