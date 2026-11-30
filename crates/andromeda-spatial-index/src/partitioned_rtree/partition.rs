//! One partition of the tree: its entries, held by place in an R-tree and by
//! identifier in the order kept beside it, and the write records a rebuild
//! respects.

use crate::partitioned_rtree::{Indexed, id_order::IdOrder, packed_rtree::PackedRTree};
use rstar::{AABB, RTreeObject};
use std::collections::HashMap;

/// One partition's entries, and the generations of the live mutations applied
/// to it since its last rebuild.
#[derive(Debug)]
pub(super) struct Partition<E: RTreeObject + Indexed, O> {
    /// The partition's entries.
    pub(super) entries: PartitionEntries<E, O>,
    /// The generation of the latest live mutation of each object in this
    /// partition (an insertion or a removal) recorded only under
    /// [`WriteTracking::Recorded`](crate::partitioned_rtree::WriteTracking::Recorded).
    pub(super) written: HashMap<<E as Indexed>::Id, u64>,
}

/// A partition's entries: the R-tree of their geometries and the identifier
/// order kept beside it.
///
/// Every change goes through both, so neither ever holds an entry the other
/// lacks.
#[derive(Debug)]
pub(super) struct PartitionEntries<E: RTreeObject, O> {
    /// The R-tree of the entries.
    pub(super) tree: PackedRTree<E>,
    /// The entries' boxes by identifier, or nothing.
    pub(super) order: O,
}

// Manual because deriving `Default` would demand `E: Default`, which no indexed
// entry satisfies; empty entries and an empty record are what is actually
// wanted.
impl<E: RTreeObject + Indexed, O: Default> Default for Partition<E, O> {
    fn default() -> Partition<E, O> {
        Partition {
            entries: PartitionEntries::default(),
            written: HashMap::new(),
        }
    }
}

// Manual because deriving `Default` would demand `E: Default`, which no indexed
// entry satisfies; an empty tree and an empty order are what is actually
// wanted.
impl<E: RTreeObject, O: Default> Default for PartitionEntries<E, O> {
    fn default() -> PartitionEntries<E, O> {
        PartitionEntries {
            tree: PackedRTree::default(),
            order: O::default(),
        }
    }
}

impl<E, O> PartitionEntries<E, O>
where
    E: RTreeObject<Envelope = AABB<[f64; 2]>> + Indexed,
    O: IdOrder<E>,
{
    /// `entries` bulk-loaded into the tree, and ordered at once.
    pub(super) fn bulk_load(entries: Vec<E>) -> PartitionEntries<E, O> {
        let order = O::of(&entries);
        PartitionEntries {
            tree: PackedRTree::bulk_load(entries),
            order,
        }
    }

    /// Add one entry.
    pub(super) fn insert(&mut self, entry: E) {
        self.order.insert(&entry);
        self.tree.insert(entry);
    }

    /// Take out one entry of the object `id` whose box has its lower corner at
    /// `corner`, if the partition holds one.
    pub(super) fn remove(&mut self, id: &<E as Indexed>::Id, corner: [f64; 2]) -> Option<E> {
        let removed = self.tree.remove(id, corner)?;
        self.order.remove(&removed);
        Some(removed)
    }

    /// Every entry, taken out.
    pub(super) fn into_entries(self) -> impl Iterator<Item = E> {
        self.tree.into_entries()
    }
}
