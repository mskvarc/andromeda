//! Whether the Attribute instances a read returns carry their clause 4.8
//! `createdAt` and `modifiedAt`.
//!
//! Clause 6.3.11 writes the system Attributes into a representation only when
//! `options` holds `sysAttrs`, and clause 4.5.5.3 settles the instances a merge
//! of Context Source answers brings together by `observedAt`, then
//! `modifiedAt`. A read whose response writes neither and whose Entities no
//! merge reaches has no reader of the instances' times. Like
//! [`ReturnedAttributes`](crate::projection::returned_attributes::ReturnedAttributes),
//! the choice states what a store may leave out, never what it must: a store
//! that holds the times at no cost returns them either way.

use crate::source_merge::SourceMerge;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;

/// Whether the Attribute instances a read returns carry their clause 4.8
/// system times.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstanceSystemTimes {
    /// Every Attribute instance the read returns carries its `createdAt` and
    /// `modifiedAt`.
    Needed,
    /// No reader of the result reads the `createdAt` or `modifiedAt` of an
    /// Attribute instance, so a store may return the Entity's Attribute
    /// instances without them. The instances of a sub-Attribute may still
    /// carry theirs, and the Entity's own times are read either way, since
    /// every reader of a retrieved Entity holds them.
    Unneeded,
}

impl InstanceSystemTimes {
    /// The choice of a read whose response writes the system times as
    /// `sys_attrs` says (clause 6.3.11), and into whose Entities `merge` says
    /// whether a Context Source answer can be merged (clause 4.5.5.3).
    #[must_use]
    pub const fn of(sys_attrs: SysAttrsInclusion, merge: SourceMerge) -> InstanceSystemTimes {
        match (sys_attrs, merge) {
            (SysAttrsInclusion::Include, SourceMerge::Unmerged | SourceMerge::Merged) | (SysAttrsInclusion::Strip, SourceMerge::Merged) => {
                InstanceSystemTimes::Needed
            }
            (SysAttrsInclusion::Strip, SourceMerge::Unmerged) => InstanceSystemTimes::Unneeded,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{projection::instance_system_times::InstanceSystemTimes, source_merge::SourceMerge};
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_read_writing_system_times_without_a_merge_needs_them() {
        assert_eq!(
            InstanceSystemTimes::of(SysAttrsInclusion::Include, SourceMerge::Unmerged),
            InstanceSystemTimes::Needed
        );
    }

    #[test]
    fn a_read_writing_system_times_with_a_merge_needs_them() {
        assert_eq!(
            InstanceSystemTimes::of(SysAttrsInclusion::Include, SourceMerge::Merged),
            InstanceSystemTimes::Needed
        );
    }

    /// Clause 4.5.5.3 settles the merged instances by `modifiedAt` even when
    /// the response writes no system time.
    #[test]
    fn a_read_stripping_system_times_with_a_merge_needs_them() {
        assert_eq!(
            InstanceSystemTimes::of(SysAttrsInclusion::Strip, SourceMerge::Merged),
            InstanceSystemTimes::Needed
        );
    }

    /// Clause 6.3.11: without `sysAttrs` the response writes no instance's
    /// `createdAt` or `modifiedAt`.
    #[test]
    fn a_read_stripping_system_times_without_a_merge_leaves_them_out() {
        assert_eq!(
            InstanceSystemTimes::of(SysAttrsInclusion::Strip, SourceMerge::Unmerged),
            InstanceSystemTimes::Unneeded
        );
    }
}
