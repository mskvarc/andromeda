//! A shape as the key of a map, looked up by a shape that holds borrowed
//! texts.
//!
//! The walk remembers answers by the texts of a value's shape (see
//! [`Shape`]), and asks about a value whose shape borrows its texts from the
//! value. A map keyed by the owned shape is read through [`ShapeView`], so a
//! hit copies nothing.

use crate::value_shape::Shape;
use std::{
    borrow::Borrow,
    hash::{Hash, Hasher},
};

/// A shape, read with its texts borrowed.
pub(crate) trait ShapeView {
    /// The shape.
    fn shape(&self) -> Shape<&str>;
}

impl ShapeView for Shape<&str> {
    fn shape(&self) -> Shape<&str> {
        *self
    }
}

impl ShapeView for Shape<Box<str>> {
    fn shape(&self) -> Shape<&str> {
        self.as_borrowed()
    }
}

impl<'v> Borrow<dyn ShapeView + 'v> for Shape<Box<str>> {
    fn borrow(&self) -> &(dyn ShapeView + 'v) {
        self
    }
}

// No derive reaches a trait object. The three impls agree with the derives of
// `Shape`, which hash and compare the owned and the borrowed texts alike, as
// `Borrow` requires.
impl PartialEq for dyn ShapeView + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.shape() == other.shape()
    }
}

impl Eq for dyn ShapeView + '_ {}

impl Hash for dyn ShapeView + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.shape().hash(state);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        shape_view::ShapeView,
        value_shape::{NodeIdentity, Shape},
    };
    use dashmap::DashMap;
    use foldhash::fast::RandomState;

    #[test]
    fn a_borrowed_shape_finds_the_owned_shape_it_equals() {
        let map: DashMap<Shape<Box<str>>, u8, RandomState> = DashMap::with_hasher(RandomState::default());
        map.insert(Shape::Literal(Some("http://example.org/t")).into_key(), 1);
        map.insert(Shape::Node(NodeIdentity::IdIsTerm).into_key(), 2);

        let literal = Shape::Literal(Some("http://example.org/t"));
        let other = Shape::Literal(Some("http://example.org/u"));
        let node: Shape<&str> = Shape::Node(NodeIdentity::IdIsTerm);
        pretty_assertions::assert_eq!(map.get(&literal as &dyn ShapeView).map(|found| *found), Some(1));
        pretty_assertions::assert_eq!(map.get(&other as &dyn ShapeView).map(|found| *found), None);
        pretty_assertions::assert_eq!(map.get(&node as &dyn ShapeView).map(|found| *found), Some(2));
    }
}
