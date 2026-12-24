//! Telling the instances one capture named from those their holders did.
//!
//! Clause 4.5.7 says that a system should maintain an `instanceId`, so a Context
//! Source may answer an instance without one. A Snapshot stores it under an
//! identifier all the same (clause 5.16.1.4). That identifier names nothing at
//! any holder: another holder that answers the same instance under one of its
//! own doesn't answer a second instance.
//!
//! The identifiers a capture mints are therefore told by themselves. They have
//! the form of every minted one ([`InstanceIdentity`]), and their UUID is of
//! version 8, whose bits RFC 9562 section 5.8 leaves to the implementation: the
//! first 48 are the mark of the capture, drawn at random when it starts. No
//! holder has them, because nothing reads a Snapshot before its capture ends.
//!
//! The twelve bits after the version say which holders answered the instance. One
//! holder answers an instance once, so an instance alike that one of them answers
//! on a later page is another one, and the capture tells the two by the identifier
//! alone.

use crate::instance_identity::InstanceIdentity;
use uuid::{Builder, Uuid, Version};

/// How many octets of a UUID the mark takes.
const MARK_LENGTH: usize = 6;

/// How many holders a [`HolderSet`] tells apart: one for each bit it takes of a UUID.
const TOLD_APART: u32 = 12;

/// Some of the holders a capture met, by the number it gave each.
///
/// The holders from the twelfth on share one place, so two sets that meet there may
/// have no holder in common.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct HolderSet(u16);

impl HolderSet {
    /// The holder of `number`, counted from 0, alone.
    #[must_use]
    pub fn of(number: usize) -> HolderSet {
        let place = u32::try_from(number).unwrap_or(u32::MAX).min(TOLD_APART - 1);
        HolderSet(1 << place)
    }

    /// These and those of `other`.
    #[must_use]
    pub const fn with(self, other: HolderSet) -> HolderSet {
        HolderSet(self.0 | other.0)
    }

    /// Whether one of these is among `other`.
    #[must_use]
    pub const fn meets(self, other: HolderSet) -> bool {
        self.0 & other.0 != 0
    }
}

/// What the identifiers one capture mints have in common, and no others.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureMark([u8; MARK_LENGTH]);

impl CaptureMark {
    /// The mark of a capture that starts now.
    #[must_use]
    pub fn draw() -> CaptureMark {
        let [mark @ .., _, _, _, _, _, _, _, _, _, _] = Uuid::new_v4().into_bytes();
        CaptureMark(mark)
    }

    /// Mint an identifier for an instance no holder named, which `holders` answered.
    #[must_use]
    pub fn mint(self, holders: HolderSet) -> InstanceIdentity {
        let mut octets = Uuid::new_v4().into_bytes();
        let (mark, rest) = octets.split_at_mut(MARK_LENGTH);
        mark.copy_from_slice(&self.0);
        for (octet, held) in rest.iter_mut().zip(holders.0.to_be_bytes()) {
            *octet = held;
        }
        InstanceIdentity::Generated(Builder::from_custom_bytes(octets).into_uuid())
    }

    /// Whether the capture minted `identity`.
    #[must_use]
    pub fn is_of(self, identity: &InstanceIdentity) -> bool {
        self.holders_of(identity).is_some()
    }

    /// The holders that answered the instance of `identity`, `None` where the
    /// capture didn't mint it.
    #[must_use]
    pub fn holders_of(self, identity: &InstanceIdentity) -> Option<HolderSet> {
        let InstanceIdentity::Generated(uuid) = identity else {
            return None;
        };
        let is_minted = uuid.get_version() == Some(Version::Custom) && uuid.as_bytes().starts_with(&self.0);
        let [_, _, _, _, _, _, high, low, ..] = uuid.into_bytes();
        // The version takes the four bits before the ones the holders do.
        is_minted.then(|| HolderSet(u16::from_be_bytes([high & 0x0F, low])))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        capture_mark::{CaptureMark, HolderSet},
        instance_identity::InstanceIdentity,
    };
    use pretty_assertions::assert_eq;

    /// The identifier reads back as the one minted, whatever stored it.
    #[test]
    fn a_capture_knows_the_identifiers_it_minted_alone() {
        let (capture, other) = (CaptureMark::draw(), CaptureMark::draw());
        let minted = capture.mint(HolderSet::default());
        let read = InstanceIdentity::from_identifier(minted.clone().into_identifier().expect("a minted identifier"));
        assert_eq!(read, minted);
        assert!(capture.is_of(&read));
        assert_ne!(capture.mint(HolderSet::default()), minted);
        for foreign in [
            other.mint(HolderSet::default()),
            InstanceIdentity::generate(),
            InstanceIdentity::from_identifier("urn:ngsi-ld:instance:1".parse().expect("a valid identifier")),
        ] {
            assert!(!capture.is_of(&foreign), "{foreign:?}");
        }
    }

    /// The holders read back from the identifier, those past the ones told apart as
    /// one of them.
    #[test]
    fn a_minted_identifier_says_which_holders_answered_the_instance() {
        let capture = CaptureMark::draw();
        for number in 0..15 {
            let holders = HolderSet::of(number).with(HolderSet::of(3));
            let minted = capture.mint(holders);
            let read = InstanceIdentity::from_identifier(minted.into_identifier().expect("a minted identifier"));
            assert_eq!(capture.holders_of(&read), Some(holders), "{number}");
            assert_eq!(CaptureMark::draw().holders_of(&read), None, "{number}");
            let met: Vec<usize> = (0..15).filter(|other| holders.meets(HolderSet::of(*other))).collect();
            let expected: Vec<usize> = (0..15).filter(|other| *other == 3 || *other == number || number.min(*other) >= 11).collect();
            assert_eq!(met, expected, "{number}");
        }
        assert!(!HolderSet::default().meets(HolderSet::of(0)));
    }
}
