//! The identifier order a partition keeps beside its R-tree, or keeps none.
//!
//! The R-tree yields its entries by place, and entries move between its leaves
//! on every insert and split, so nothing can point into it by position. A
//! partition that answers in identifier order therefore keeps every entry's
//! box a second time, under its object's identifier, in a map ordered as the
//! identifiers are. The map is changed with the tree under the partition's
//! write lock and loaded with the tree's bulk load, so a reader holding the
//! read lock sees the two agree. An index whose partitions are never read in
//! identifier order keeps [`UnkeptIdOrder`], which holds and costs nothing.

use crate::partitioned_rtree::Indexed;
use rstar::{AABB, RTreeObject};
use smallvec::SmallVec;
use std::{borrow::Borrow, collections::BTreeMap, fmt::Debug, ops::RangeBounds};

/// What a partition keeps beside its R-tree to read its entries in
/// identifier order.
///
/// Every entry the tree takes is recorded here and every entry it gives up is
/// forgotten here, under the same lock, so the two hold the same entries.
pub trait IdOrder<E: RTreeObject + Indexed>: Default + Debug {
    /// The order of `entries`, built at once for a bulk load of them.
    fn of(entries: &[E]) -> Self;

    /// Record an entry the tree takes.
    fn insert(&mut self, entry: &E);

    /// Forget an entry the tree gives up.
    fn remove(&mut self, entry: &E);
}

/// No identifier order: the partition is read by place alone.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UnkeptIdOrder;

impl<E: RTreeObject + Indexed> IdOrder<E> for UnkeptIdOrder {
    fn of(_: &[E]) -> UnkeptIdOrder {
        UnkeptIdOrder
    }

    fn insert(&mut self, _: &E) {}

    fn remove(&mut self, _: &E) {}
}

/// Every box of a partition under its object's identifier, in identifier
/// order.
///
/// A value holds as many boxes as the object has entries in the partition:
/// one for almost every object, held in place, and more for an object of
/// several instances or one held under its old and its new geometry while a
/// change of it is pending. An entry costs the map about 50 bytes, its
/// identifier shared with the tree's entry.
#[derive(Debug)]
pub struct KeptIdOrder<Id> {
    /// The boxes of each object the partition holds, by its identifier.
    boxes: BTreeMap<Id, SmallVec<AABB<[f64; 2]>, 1>>,
}

// Manual because deriving `Default` would demand `Id: Default`, which no
// identifier satisfies; an empty map is what is actually wanted.
impl<Id> Default for KeptIdOrder<Id> {
    fn default() -> KeptIdOrder<Id> {
        KeptIdOrder { boxes: BTreeMap::new() }
    }
}

impl<Id: Ord> KeptIdOrder<Id> {
    /// How many objects the partition holds.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.boxes.len()
    }

    /// Whether the partition holds no object.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    /// The boxes of the object `id`, `None` when the partition holds none of
    /// it.
    pub fn boxes_of<Q>(&self, id: &Q) -> Option<&[AABB<[f64; 2]>]>
    where
        Id: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.boxes.get(id).map(SmallVec::as_slice)
    }

    /// The objects whose identifier `range` holds, each with its boxes, in
    /// identifier order, readable from either end.
    pub fn range<Q>(&self, range: impl RangeBounds<Q>) -> impl DoubleEndedIterator<Item = (&Id, &[AABB<[f64; 2]>])>
    where
        Id: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.boxes.range(range).map(|(id, boxes)| (id, boxes.as_slice()))
    }
}

impl<E> IdOrder<E> for KeptIdOrder<<E as Indexed>::Id>
where
    E: RTreeObject<Envelope = AABB<[f64; 2]>> + Indexed,
    <E as Indexed>::Id: Ord,
{
    fn of(entries: &[E]) -> KeptIdOrder<<E as Indexed>::Id> {
        let mut placed: Vec<(&<E as Indexed>::Id, AABB<[f64; 2]>)> = entries.iter().map(|entry| (entry.id(), entry.envelope())).collect();
        placed.sort_by(|left, right| left.0.cmp(right.0));
        let boxes = placed.chunk_by(|left, right| left.0 == right.0).filter_map(|run| {
            let (id, _) = run.first()?;
            // clone: the entries move into the tree, so the order holds its own handle of each identifier
            Some((<E as Indexed>::Id::clone(id), run.iter().map(|(_, envelope)| *envelope).collect()))
        });
        KeptIdOrder { boxes: boxes.collect() }
    }

    fn insert(&mut self, entry: &E) {
        let envelope = entry.envelope();
        match self.boxes.get_mut(entry.id()) {
            Some(boxes) => boxes.push(envelope),
            None => {
                // clone: the entry moves into the tree, so the order holds its own handle of the identifier
                self.boxes.insert(entry.id().clone(), SmallVec::from([envelope]));
            }
        }
    }

    fn remove(&mut self, entry: &E) {
        let Some(boxes) = self.boxes.get_mut(entry.id()) else {
            return;
        };
        let envelope = entry.envelope();
        if let Some(position) = boxes.iter().position(|held| *held == envelope) {
            boxes.swap_remove(position);
        }
        if boxes.is_empty() {
            self.boxes.remove(entry.id());
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::partitioned_rtree::{
        Indexed,
        id_order::{IdOrder, KeptIdOrder},
    };
    use pretty_assertions::assert_eq;
    use rstar::{AABB, RTreeObject};

    /// A box named by a number.
    #[derive(Debug, Clone, PartialEq)]
    struct Marker {
        /// The number naming the box.
        id: u32,
        /// The box.
        envelope: AABB<[f64; 2]>,
    }

    impl RTreeObject for Marker {
        type Envelope = AABB<[f64; 2]>;

        fn envelope(&self) -> AABB<[f64; 2]> {
            self.envelope
        }
    }

    impl Indexed for Marker {
        type Id = u32;

        fn id(&self) -> &u32 {
            &self.id
        }
    }

    fn at(id: u32, longitude: f64) -> Marker {
        Marker {
            id,
            envelope: AABB::from_point([longitude, 0.0]),
        }
    }

    fn held(order: &KeptIdOrder<u32>) -> Vec<(u32, Vec<f64>)> {
        order
            .range::<u32>(..)
            .map(|(id, boxes)| (*id, boxes.iter().map(|envelope| envelope.lower()[0]).collect()))
            .collect()
    }

    #[test]
    fn a_bulk_load_holds_every_box_under_its_identifier_in_order() {
        let order = <KeptIdOrder<u32> as IdOrder<Marker>>::of(&[at(3, 3.0), at(1, 1.0), at(3, 4.0), at(2, 2.0)]);
        assert_eq!(held(&order), vec![(1, vec![1.0]), (2, vec![2.0]), (3, vec![3.0, 4.0])]);
        assert_eq!(order.len(), 3);
    }

    #[test]
    fn removing_one_of_two_boxes_keeps_the_other_and_the_last_drops_the_identifier() {
        let mut order = KeptIdOrder::default();
        IdOrder::<Marker>::insert(&mut order, &at(1, 1.0));
        IdOrder::<Marker>::insert(&mut order, &at(1, 5.0));
        IdOrder::<Marker>::remove(&mut order, &at(1, 1.0));
        assert_eq!(held(&order), vec![(1, vec![5.0])]);
        IdOrder::<Marker>::remove(&mut order, &at(1, 5.0));
        assert!(order.is_empty());
    }

    #[test]
    fn the_boxes_of_an_identifier_are_found_by_it_and_a_range_reads_backwards() {
        let order = <KeptIdOrder<u32> as IdOrder<Marker>>::of(&[at(1, 1.0), at(2, 2.0), at(3, 3.0)]);
        assert_eq!(order.boxes_of(&2), Some([AABB::from_point([2.0, 0.0])].as_slice()));
        assert_eq!(order.boxes_of(&4), None);
        assert_eq!(order.range(..3_u32).rev().map(|(id, _)| *id).collect::<Vec<_>>(), vec![2, 1]);
    }
}
