//! The member names of the objects open in a walk over a JSON text, checked
//! for a name written twice in one object (IETF RFC 8259 section 4 gives a
//! repeated name no meaning).
//!
//! A name of a small object is compared with each earlier name of its object.
//! Past a handful of names, an object's names move into a hashed set. The set
//! an object at one of the first few places among the open objects hashed its
//! names in is cleared when the object closes and kept for the next object
//! hashed at that place, so neighbouring objects of many members share one
//! set and its room instead of each building its own. Clearing a set costs as
//! much as its room, so a set that grew past a modest room is dropped rather
//! than kept: one object of very many members cannot make every later
//! neighbour pay for its room. A kept set is only ever cleared, never thinned,
//! so how often it grows depends on how many names it holds alone.

use std::{borrow::Cow, collections::HashSet};

/// How many member names an object is checked for repeats against by
/// comparing each with the next; past it the names are hashed.
const COMPARED_NAMES: usize = 8;

/// At how many places among the open objects, outermost first, a set an
/// object hashed its names in is kept for the next object at that place: an
/// Entity, its Attributes, their sub-attributes and the members of their
/// values.
const REUSED_PLACES: usize = 4;

/// The most room a cleared set may have to be kept for the next object at
/// its place; a larger one is dropped when its object closes.
const SPARE_CAPACITY: usize = 256;

/// Whether a member name was new to its object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remembered {
    /// The object named no member so before.
    New,
    /// The object named a member so before: the name is written twice.
    Repeated,
}

/// How the names of one open object are held.
#[derive(Debug)]
enum HeldNames<'a> {
    /// Few enough to compare: they start at this index of the compared
    /// names.
    Compared(usize),
    /// Hashed, for an object of many members.
    Hashed(HashSet<Cow<'a, str>>),
}

/// The names of one open object, kept by the walk with the rest of what it
/// keeps of the object.
#[derive(Debug)]
pub struct ObjectNames<'a> {
    /// How the object's names are held.
    held: HeldNames<'a>,
    /// How many objects enclose the object.
    place: usize,
}

/// The member names of the objects open at a walk's position.
#[derive(Debug, Default)]
pub struct OpenMemberNames<'a> {
    /// How many objects are open.
    open: usize,
    /// The names of the open objects whose names are compared, outer objects
    /// first.
    compared: Vec<Cow<'a, str>>,
    /// For each of the first [`REUSED_PLACES`] places, the cleared set the
    /// last object hashed at that place left, once one has closed.
    spare: [Option<HashSet<Cow<'a, str>>>; REUSED_PLACES],
}

impl<'a> OpenMemberNames<'a> {
    /// An object opens inside the objects open so far; the names it is given
    /// back are handed to [`OpenMemberNames::remember`] for each of its
    /// members, and to [`OpenMemberNames::close`] when it closes.
    pub const fn open(&mut self) -> ObjectNames<'a> {
        let place = self.open;
        self.open = self.open.saturating_add(1);
        ObjectNames {
            held: HeldNames::Compared(self.compared.len()),
            place,
        }
    }

    /// The innermost open object, whose names are `object`, closes, and its
    /// names with it.
    pub fn close(&mut self, object: ObjectNames<'a>) {
        self.open = object.place;
        match object.held {
            HeldNames::Compared(first) => self.compared.truncate(first),
            HeldNames::Hashed(mut names) => {
                if let Some(spare) = self.spare.get_mut(object.place)
                    && names.capacity() <= SPARE_CAPACITY
                {
                    names.clear();
                    *spare = Some(names);
                }
            }
        }
    }

    /// Keep `name` as the next member name of the innermost open object,
    /// whose names are `object`, and tell whether that object named a member
    /// so before.
    pub fn remember(&mut self, object: &mut ObjectNames<'a>, name: Cow<'a, str>) -> Remembered {
        match &mut object.held {
            HeldNames::Compared(first) => {
                let first = *first;
                let earlier = self.compared.get(first..).unwrap_or_default();
                if earlier.contains(&name) {
                    return Remembered::Repeated;
                }
                if earlier.len() < COMPARED_NAMES {
                    self.compared.push(name);
                } else {
                    let mut names = self.spare.get_mut(object.place).and_then(Option::take).unwrap_or_default();
                    names.extend(self.compared.drain(first..));
                    names.insert(name);
                    object.held = HeldNames::Hashed(names);
                }
                Remembered::New
            }
            HeldNames::Hashed(names) => {
                if names.insert(name) {
                    Remembered::New
                } else {
                    Remembered::Repeated
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::json_value::open_member_names::{COMPARED_NAMES, ObjectNames, OpenMemberNames, Remembered, SPARE_CAPACITY};
    use std::borrow::Cow;

    /// More names than an object compares, so the last of them is hashed.
    const MANY: [&str; 9] = ["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8"];

    /// Whether each of `written`, remembered in turn in the object whose
    /// names are `object`, was new.
    fn remembered(names: &mut OpenMemberNames<'static>, object: &mut ObjectNames<'static>, written: &[&'static str]) -> Vec<Remembered> {
        written.iter().map(|name| names.remember(object, Cow::Borrowed(*name))).collect()
    }

    #[test]
    fn a_name_repeats_only_in_its_own_object_on_either_side_of_the_hashing_bound() {
        assert!(MANY.len() > COMPARED_NAMES);
        let mut names = OpenMemberNames::default();
        let mut outer = names.open();
        assert_eq!(remembered(&mut names, &mut outer, &MANY), vec![Remembered::New; MANY.len()]);
        let mut inner = names.open();
        assert_eq!(remembered(&mut names, &mut inner, &MANY), vec![Remembered::New; MANY.len()]);
        assert_eq!(remembered(&mut names, &mut inner, &["m8"]), [Remembered::Repeated]);
        names.close(inner);
        assert_eq!(remembered(&mut names, &mut outer, &["x", "m3"]), [Remembered::New, Remembered::Repeated]);
        names.close(outer);
        let mut next = names.open();
        assert_eq!(remembered(&mut names, &mut next, &MANY), vec![Remembered::New; MANY.len()]);
    }

    #[test]
    fn a_small_object_inside_a_hashed_one_compares_its_own_names() {
        let mut names = OpenMemberNames::default();
        let mut outer = names.open();
        assert_eq!(remembered(&mut names, &mut outer, &MANY), vec![Remembered::New; MANY.len()]);
        let mut inner = names.open();
        assert_eq!(
            remembered(&mut names, &mut inner, &["m0", "m1", "m0"]),
            [Remembered::New, Remembered::New, Remembered::Repeated]
        );
        names.close(inner);
        assert_eq!(remembered(&mut names, &mut outer, &["m1"]), [Remembered::Repeated]);
    }

    /// A neighbour of an object of very many members finds no set of that
    /// object's room kept for it, so closing it costs its own room alone.
    #[test]
    fn a_set_grown_past_the_spare_room_is_dropped_when_its_object_closes() {
        let many: Vec<String> = (0..10_000).map(|index| format!("k{index}")).collect();
        let mut names = OpenMemberNames::default();
        let entity = names.open();
        let mut large = names.open();
        for name in &many {
            assert_eq!(names.remember(&mut large, Cow::Owned(name.clone())), Remembered::New);
        }
        names.close(large);
        assert!(names.spare[1].is_none());
        let mut small = names.open();
        assert_eq!(remembered(&mut names, &mut small, &MANY), vec![Remembered::New; MANY.len()]);
        names.close(small);
        assert!(names.spare[1].as_ref().is_some_and(|kept| kept.capacity() <= SPARE_CAPACITY));
        names.close(entity);
    }
}
