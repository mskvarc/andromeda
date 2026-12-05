//! Where the key walk stands in the value it reads.
//!
//! The steps from the top of the value down are kept on the walk's own stack,
//! each borrowed from the frame that took it, so a value the rules admit
//! builds no pointer and only a refusal spells one.

use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, PathSegment};

/// The steps from the top of the walked value down to where the walk stands.
#[derive(Clone, Copy, Debug)]
pub(super) enum Trail<'t> {
    /// The top of the walked value.
    Top,
    /// One step below another place.
    Below {
        /// Where the step is taken from.
        parent: &'t Trail<'t>,
        /// The step.
        step: PathSegment<'t>,
    },
}

impl Trail<'_> {
    /// The member `name` of the object standing here.
    pub(super) const fn member<'a>(&'a self, name: &'a str) -> Trail<'a> {
        Trail::Below {
            parent: self,
            step: PathSegment::Member(name),
        }
    }

    /// The element at `index` of the array standing here.
    pub(super) const fn index(&self, index: usize) -> Trail<'_> {
        Trail::Below {
            parent: self,
            step: PathSegment::Index(index),
        }
    }

    /// The pointer to where the walk stands.
    pub(super) fn pointer(&self) -> JsonPointer {
        let mut steps = Vec::new();
        let mut at = self;
        while let Trail::Below { parent, step } = at {
            steps.push(*step);
            at = parent;
        }
        steps.reverse();
        JsonPointer::from_walk(&steps)
    }

    /// The pointer to the key `name` of the object standing here.
    pub(super) fn pointer_to(&self, name: &str) -> JsonPointer {
        self.member(name).pointer()
    }
}

#[cfg(test)]
mod tests {
    use crate::compact_key_admission::trail::Trail;

    #[test]
    fn the_top_is_the_root_pointer() {
        pretty_assertions::assert_eq!(Trail::Top.pointer().to_string(), "/");
    }

    #[test]
    fn the_steps_spell_the_pointer_from_the_top_down() {
        let top = Trail::Top;
        let member = top.member("a~b");
        let element = member.index(2);
        pretty_assertions::assert_eq!(element.pointer().to_string(), "/a~0b/2");
        pretty_assertions::assert_eq!(element.pointer_to("c/d").to_string(), "/a~0b/2/c~1d");
    }
}
