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

use crate::instance_identity::InstanceIdentity;
use uuid::{Builder, Uuid, Version};

/// How many octets of a UUID the mark takes.
const MARK_LENGTH: usize = 6;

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

    /// Mint an identifier for an instance no holder named.
    #[must_use]
    pub fn mint(self) -> InstanceIdentity {
        let mut octets = Uuid::new_v4().into_bytes();
        let (mark, _) = octets.split_at_mut(MARK_LENGTH);
        mark.copy_from_slice(&self.0);
        InstanceIdentity::Generated(Builder::from_custom_bytes(octets).into_uuid())
    }

    /// Whether the capture minted `identity`.
    #[must_use]
    pub fn is_of(self, identity: &InstanceIdentity) -> bool {
        match identity {
            InstanceIdentity::Generated(uuid) => uuid.get_version() == Some(Version::Custom) && uuid.as_bytes().starts_with(&self.0),
            InstanceIdentity::Verbatim(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{capture_mark::CaptureMark, instance_identity::InstanceIdentity};
    use pretty_assertions::assert_eq;

    /// The identifier reads back as the one minted, whatever stored it.
    #[test]
    fn a_capture_knows_the_identifiers_it_minted_alone() {
        let (capture, other) = (CaptureMark::draw(), CaptureMark::draw());
        let minted = capture.mint();
        let read = InstanceIdentity::from_identifier(minted.clone().into_identifier().expect("a minted identifier"));
        assert_eq!(read, minted);
        assert!(capture.is_of(&read));
        assert_ne!(capture.mint(), minted);
        for foreign in [
            other.mint(),
            InstanceIdentity::generate(),
            InstanceIdentity::from_identifier("urn:ngsi-ld:instance:1".parse().expect("a valid identifier")),
        ] {
            assert!(!capture.is_of(&foreign), "{foreign:?}");
        }
    }
}
