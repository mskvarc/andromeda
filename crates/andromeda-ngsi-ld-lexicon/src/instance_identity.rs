//! The two shapes a temporal instance identifier is held in.

use crate::{identifier::Identifier, ngsi_ld_urn::NgsiLdUrnError};
use andromeda_ngsi_ld_vocabulary::urn_namespace::{NGSI_LD_URN_NID, NGSI_LD_URN_PREFIX};
use derive_more::Display;
use urn_rs::UrnBuilder;
use uuid::Uuid;

/// How one temporal instance identifier is held between storage and rendering.
///
/// Clause 4.5.7 says a system should maintain an `instanceId`: a client may
/// supply its own and the broker should keep it, while the broker mints one
/// for every instance a client did not name. Holding both as text would lose
/// the fact that the far more common broker-minted case is a UUID, and would
/// repeat the URN prefix on every history row, so the two populations are held
/// apart and one instance carries exactly one of them.
///
/// An identifier in the form the broker mints keeps only its [`Uuid`] and is
/// re-rendered through the permanently stable template. Any other, an older
/// broker-minted spelling the template cannot reproduce byte for byte among
/// them, is kept verbatim, because re-rendering it would hand a client a
/// different identifier than the one it already holds.
///
/// The shape does not say who gave the identifier: a client that copies a
/// history writes the ones the broker minted for it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum InstanceIdentity {
    /// An identifier in the form the broker mints, kept as its UUID alone.
    Generated(Uuid),
    /// Any other identifier, kept exactly as it was received.
    Verbatim(Identifier),
}

impl InstanceIdentity {
    /// Mint an identifier for an instance the client did not name.
    ///
    /// The UUID is version 7, so minted identifiers sort by the instant they
    /// were minted and cluster in the index that carries them. That is why this
    /// client-visible identifier departs from the version 4 every other
    /// broker-minted resource URN carries ([`crate::ngsi_ld_urn`]): one is
    /// written per history row, the index locality is worth more than hiding
    /// the mint time, and the instance already carries its own `createdAt` and
    /// `observedAt`.
    ///
    /// The rendered identifier (`urn:ngsi-ld:attribute:instance:<uuid>`) is
    /// also the one deliberate exception to the `urn:ngsi-ld:<Kind>:<id>`
    /// shape: its kind is lowercase and two segments deep. The exception is
    /// permanent. The template must keep rendering an identifier already handed
    /// to a client byte for byte, so it is never "fixed" to the `PascalCase`,
    /// single-segment shape.
    #[must_use]
    pub fn generate() -> InstanceIdentity {
        InstanceIdentity::Generated(Uuid::now_v7())
    }

    /// Read an identifier back from the URI it was received or stored as.
    ///
    /// An identifier is taken as [`Generated`](InstanceIdentity::Generated)
    /// only when rendering its UUID through the template reproduces
    /// the input exactly. That test, rather than a prefix match, is what makes
    /// the split lossless: an identifier that merely resembles the template (a
    /// non-canonical UUID spelling, a URN carrying a resolution component, a
    /// trailing segment such as a write ordinal) is kept verbatim instead of
    /// being silently rewritten.
    #[must_use]
    pub fn from_identifier(identifier: Identifier) -> InstanceIdentity {
        match generated_uuid_of(&identifier) {
            Some(uuid) => InstanceIdentity::Generated(uuid),
            None => InstanceIdentity::Verbatim(identifier),
        }
    }

    /// The identifier a client sees for this instance.
    ///
    /// Rendering is total: a generated identifier is spelled out from its UUID
    /// rather than reparsed, so no stored value can make an instance
    /// unrenderable.
    #[must_use]
    pub const fn rendered(&self) -> RenderedInstanceId<'_> {
        match self {
            InstanceIdentity::Generated(uuid) => RenderedInstanceId::Generated(*uuid),
            InstanceIdentity::Verbatim(identifier) => RenderedInstanceId::Verbatim(identifier),
        }
    }

    /// The identifier a client sees for this instance, as the `instanceId` an
    /// instance carries: a verbatim one as it is held, a generated one built as
    /// the URN [`rendered`](InstanceIdentity::rendered) spells, without that
    /// spelling being read back.
    ///
    /// # Errors
    ///
    /// Never in practice: the template spells a URN of 67 octets for every
    /// UUID, well within the identifier bound.
    pub fn into_identifier(self) -> Result<Identifier, NgsiLdUrnError> {
        match self {
            InstanceIdentity::Generated(uuid) => Ok(Identifier::try_from(
                UrnBuilder::new(NGSI_LD_URN_NID, &format!("{GENERATED_NSS_PREFIX}{}", uuid.hyphenated())).build()?,
            )?),
            InstanceIdentity::Verbatim(identifier) => Ok(identifier),
        }
    }
}

/// One temporal instance identifier in the spelling a client receives.
///
/// The generated arm carries the permanently stable template. The template is
/// never changed and never stored: a generated identifier is spelled out from
/// its UUID every time it is rendered.
#[derive(Clone, Copy, Debug, Display, Eq, Hash, PartialEq)]
pub enum RenderedInstanceId<'a> {
    /// A broker-minted identifier, spelled through the template.
    #[display("{NGSI_LD_URN_PREFIX}{GENERATED_NSS_PREFIX}{}", _0.hyphenated())]
    Generated(Uuid),
    /// A client-supplied identifier, in the exact spelling it arrived in.
    #[display("{_0}")]
    Verbatim(&'a Identifier),
}

impl RenderedInstanceId<'_> {
    /// What the identifier of every generated instance starts with. The
    /// hyphenated lowercase text of its UUID follows, and nothing after it.
    #[must_use]
    pub fn generated_prefix() -> String {
        format!("{NGSI_LD_URN_PREFIX}{GENERATED_NSS_PREFIX}")
    }
}

/// The namespace-specific prefix a broker-minted identifier carries.
const GENERATED_NSS_PREFIX: &str = "attribute:instance:";

/// The UUID a generated identifier carries, when the template reproduces it
/// exactly. The identifier is then spelled as the NGSI-LD URN prefix, the
/// namespace-specific prefix and the UUID's own hyphenated lowercase text, with
/// nothing after it.
fn generated_uuid_of(identifier: &Identifier) -> Option<Uuid> {
    let urn = identifier.as_urn()?;
    if urn.nid() != NGSI_LD_URN_NID {
        return None;
    }
    let candidate = urn.nss().strip_prefix(GENERATED_NSS_PREFIX)?;
    let uuid = Uuid::try_parse(candidate).ok()?;
    let mut buffer = Uuid::encode_buffer();
    let canonical: &str = uuid.hyphenated().encode_lower(&mut buffer);
    let spelled = identifier
        .as_str()
        .strip_prefix(NGSI_LD_URN_PREFIX)
        .and_then(|rest| rest.strip_prefix(GENERATED_NSS_PREFIX));
    (spelled == Some(canonical)).then_some(uuid)
}

#[cfg(test)]
mod tests {
    use crate::{
        identifier::Identifier,
        instance_identity::{InstanceIdentity, RenderedInstanceId},
    };
    use proptest::prelude::*;
    use uuid::{Uuid, Version};

    #[test]
    fn a_generated_identifier_renders_through_the_permanent_template() {
        let uuid = Uuid::from_u128(0x0194_2f6c_7f00_7000_8000_0000_0000_0001);
        pretty_assertions::assert_eq!(
            RenderedInstanceId::Generated(uuid).to_string(),
            "urn:ngsi-ld:attribute:instance:01942f6c-7f00-7000-8000-000000000001"
        );
        pretty_assertions::assert_eq!(
            format!("{}{uuid}", RenderedInstanceId::generated_prefix()),
            RenderedInstanceId::Generated(uuid).to_string()
        );
    }

    #[test]
    fn a_minted_identifier_carries_a_version_7_uuid() {
        assert!(matches!(
            InstanceIdentity::generate(),
            InstanceIdentity::Generated(uuid) if uuid.get_version() == Some(Version::SortRand)
        ));
    }

    /// A write identifier plus an ordinal is no template spelling: the template
    /// holds one value, so re-rendering it would change an identifier clients
    /// hold. So is an upper-case or unhyphenated UUID.
    #[test]
    fn an_identifier_the_template_does_not_reproduce_is_held_verbatim_and_rendered_unchanged() {
        for row in [
            "urn:ngsi-ld:my-own:instance:42",
            "https://example.org/instances/1",
            "urn:ngsi-ld:scope:instance:01942f6c-7f00-7000-8000-000000000001",
            "urn:ngsi-ld:attribute:instance:not-a-uuid",
            "urn:ngsi-ld:attribute:instance:01942f6c-7f00-7000-8000-000000000001:0",
            "urn:ngsi-ld:attribute:instance:01942F6C-7F00-7000-8000-000000000001",
            "urn:ngsi-ld:attribute:instance:01942f6c7f0070008000000000000001",
        ] {
            let identifier: Identifier = row.parse().expect(row);
            let identity = InstanceIdentity::from_identifier(identifier.clone());
            pretty_assertions::assert_eq!(&identity, &InstanceIdentity::Verbatim(identifier), "{row}");
            pretty_assertions::assert_eq!(identity.rendered().to_string(), row);
        }
    }

    /// The identifier a generated identity builds is the one its rendering
    /// spells, and it reads back as the same generated identity.
    fn spells_its_own_identifier(uuid: Uuid) {
        let identity = InstanceIdentity::Generated(uuid);
        let rendered = identity.rendered().to_string();
        let identifier = identity.clone().into_identifier();
        pretty_assertions::assert_eq!(identifier.as_ref().map(|id| id.as_str().to_owned()), Ok(rendered));
        pretty_assertions::assert_eq!(identifier.map(InstanceIdentity::from_identifier), Ok(identity));
    }

    #[test]
    fn the_nil_and_the_max_uuid_spell_their_own_identifiers() {
        spells_its_own_identifier(Uuid::nil());
        spells_its_own_identifier(Uuid::max());
    }

    proptest! {
        #[test]
        fn every_generated_identifier_is_the_identifier_its_rendering_spells(uuid in any::<u128>().prop_map(Uuid::from_u128)) {
            spells_its_own_identifier(uuid);
        }
    }

    #[test]
    fn a_verbatim_identifier_is_handed_back_as_it_is_held() {
        let row = "urn:ngsi-ld:attribute:instance:01942F6C-7F00-7000-8000-000000000001";
        let identifier: Identifier = row.parse().expect(row);
        pretty_assertions::assert_eq!(
            InstanceIdentity::Verbatim(identifier).into_identifier().map(|id| id.as_str().to_owned()),
            Ok(row.to_owned())
        );
    }
}
