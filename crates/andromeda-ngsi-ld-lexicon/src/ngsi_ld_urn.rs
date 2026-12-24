//! The `urn:ngsi-ld:<Kind>:<id>` identifiers the broker generates for its own resources.
//!
//! Every broker-minted resource kind has one typed identifier here, and each
//! type is the only place its identifier format is written. The shape follows
//! Annex A.3 of ETSI GS CIM 009 v1.9.1: the lowercase `urn:ngsi-ld:` prefix, a
//! `PascalCase` kind naming the resource, and exactly one colon-free local id.
//!
//! Which RFC 9562 UUID version a mint carries is decided per use:
//!
//! - version 4 for identifiers a client sees on low-volume resources, because a
//!   random identifier publishes nothing, where a version 7 one would publish
//!   its creation time and a version 1 or 6 one a node identifier;
//! - version 5 for identifiers derived from content, so equal content shares
//!   one identifier ([`JsonLdContextId::content_derived`]), and for the
//!   notification a queued delivery owes, so every attempt carries the same
//!   identifier ([`NotificationId::queued`]).
//!
//! Versions 1, 3 and 6 are never used: 1 and 6 embed a node identifier and 3
//! hashes with MD5. The high-volume and ordered identities take version 7 and
//! live beside the types they identify: write records and leases are bare
//! UUIDs, and temporal Attribute and scope instances are the lowercase
//! `urn:ngsi-ld:attribute:instance:<uuid>` family whose shape is permanent
//! ([`crate::instance_identity::InstanceIdentity`]).
//!
//! Every `urn:ngsi-ld:<Kind>:<id>` URN the broker builds, these and the tenant
//! and context source identifiers, is built by [`ngsi_ld_urn`], and every one
//! it reads is taken apart by its namespace and namespace-specific string.

use crate::{identifier::Identifier, identifier_length::IdentifierTooLong, parsed_text::ParsedText};
use andromeda_ngsi_ld_vocabulary::{
    compact::classes as compact_classes,
    urn_namespace::{NGSI_LD_URN_NID, NGSI_LD_URN_PREFIX},
};
use derive_more::{AsRef, Deref, Display};
use iri_rs::{InvalidIri, IriBuf};
use serde::{Deserialize, Serialize, Serializer};
use std::str::FromStr;
use thiserror::Error;
use urn_rs::{Urn, UrnBuilder};
use uuid::Uuid;

/// The URN `urn:ngsi-ld:<kind>:<local>` (Annex A.3).
///
/// # Errors
///
/// Returns the [`urn_rs::Error`] of a `kind` or `local` that a URN's
/// namespace-specific string cannot hold as written.
pub fn ngsi_ld_urn(kind: &str, local: &str) -> Result<Urn, urn_rs::Error> {
    UrnBuilder::new(NGSI_LD_URN_NID, &format!("{kind}:{local}")).build()
}

/// Why `urn:ngsi-ld:<kind>:<local>` names no [`Identifier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NgsiLdUrnError {
    /// The kind or the local id spells no namespace-specific string.
    #[error("the identifier spells no URN: {0}")]
    Urn(#[from] urn_rs::Error),
    /// The URN is longer than an identifier may be.
    #[error(transparent)]
    TooLong(#[from] IdentifierTooLong),
}

/// The identifier `urn:ngsi-ld:<kind>:<local>`, held to the identifier bound.
///
/// # Errors
///
/// Returns [`NgsiLdUrnError::Urn`] for a `kind` or `local` that a URN cannot
/// hold as written, and [`NgsiLdUrnError::TooLong`] when the URN is longer than
/// an identifier may be.
pub fn ngsi_ld_identifier(kind: &str, local: &str) -> Result<Identifier, NgsiLdUrnError> {
    Ok(Identifier::try_from(ngsi_ld_urn(kind, local)?)?)
}

/// Declares one `urn:ngsi-ld:<Kind>:<id>` newtype over [`Urn`] together with its
/// parse-error enum.
///
/// Expands to a struct that serialises as its URN string and rejects, at
/// deserialisation, any value that is not a URN, does not use the `ngsi-ld`
/// namespace, does not carry the given kind as its first NSS segment, or is
/// longer than [`IDENTIFIER_BYTE_LIMIT`]. The length bound exists so that every such
/// identifier converts into an [`Identifier`] without a second, fallible check.
///
/// The kind is a constant string. For a kind the core context names it is the
/// compact class term the vocabulary generates, so the identifier and the type
/// discriminator of a resource spell their kind once.
///
/// [`IDENTIFIER_BYTE_LIMIT`]: crate::identifier_length::IDENTIFIER_BYTE_LIMIT
macro_rules! ngsi_ld_urn_id {
    ($name:ident, $error:ident, $kind:expr) => {
        #[doc = concat!("A `urn:", andromeda_ngsi_ld_vocabulary::ngsi_ld_urn_nid!(), ":<Kind>:<id>` identifier whose kind is [`", stringify!($name), "::KIND`].")]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Display, AsRef, Deref)]
        #[display("{_0}")]
        #[serde(try_from = "ParsedText<Self>", into = "String")]
        pub struct $name(Urn);

        #[doc = concat!("Why a value could not be read as a [`", stringify!($name), "`].")]
        #[derive(Debug, Error, Clone, PartialEq, Eq)]
        pub enum $error {
            /// The value is not a syntactically valid URN at all.
            #[error("invalid URN: {0}")]
            InvalidUrn(#[source] urn_rs::Error),
            /// The URN names a different kind of resource.
            #[error("identifier must use the '{prefix}{kind}:' prefix", prefix = NGSI_LD_URN_PREFIX, kind = $kind)]
            WrongConstant,
            /// The URN carries the right prefix but no identifier after it.
            #[error("identifier suffix must not be empty")]
            EmptyId,
            /// The identifier itself contains a `:`, which would make the kind ambiguous.
            #[error("identifier suffix must not contain ':'")]
            ExtraColonInSuffix,
            /// The identifier is longer than any identifier may be.
            #[error(transparent)]
            TooLong(#[from] IdentifierTooLong),
        }

        impl $name {
            /// The resource kind this identifier names.
            pub const KIND: &'static str = $kind;

            /// Borrow the identifier as the URN it wraps.
            pub const fn as_urn(&self) -> &Urn {
                &self.0
            }

            /// Mint a fresh identifier of this kind around a random (RFC 9562
            /// version 4) UUID.
            ///
            /// # Errors
            ///
            #[doc = concat!("Never in practice: a hyphenated UUID is a valid, colon-free local id well within the identifier bound, so every [`", stringify!($error), "`] variant is unreachable here.")]
            pub fn mint() -> Result<Self, $error> {
                Self::around_uuid(Uuid::new_v4())
            }

            /// The identifier of this kind whose local id is `uuid`, hyphenated.
            fn around_uuid(uuid: Uuid) -> Result<Self, $error> {
                Self::around_local_id(uuid.hyphenated().encode_lower(&mut Uuid::encode_buffer()))
            }

            /// The identifier of this kind whose local id is `local`.
            fn around_local_id(local: &str) -> Result<Self, $error> {
                Self::try_from(ngsi_ld_urn(Self::KIND, local).map_err($error::InvalidUrn)?)
            }
        }

        impl TryFrom<Urn> for $name {
            type Error = $error;

            fn try_from(value: Urn) -> Result<Self, Self::Error> {
                IdentifierTooLong::check(value.as_str())?;
                let local = (value.nid() == NGSI_LD_URN_NID)
                    .then(|| value.nss().strip_prefix(Self::KIND)?.strip_prefix(':'))
                    .flatten()
                    .ok_or($error::WrongConstant)?;
                if local.is_empty() {
                    return Err($error::EmptyId);
                }
                if local.contains(':') {
                    return Err($error::ExtraColonInSuffix);
                }
                Ok(Self(value))
            }
        }

        impl TryFrom<&Urn> for $name {
            type Error = $error;

            fn try_from(value: &Urn) -> Result<Self, Self::Error> {
                value.as_str().try_into()
            }
        }

        impl TryFrom<&str> for $name {
            type Error = $error;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                value.parse::<Urn>().map_err($error::InvalidUrn)?.try_into()
            }
        }

        $crate::impl_try_from_parsed_text!($name);

        impl FromStr for $name {
            type Err = $error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.try_into()
            }
        }

        impl From<$name> for Urn {
            fn from(value: $name) -> Urn {
                value.0
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0.to_string()
            }
        }

        impl From<$name> for Identifier {
            fn from(value: $name) -> Identifier {
                Identifier::from_bounded_urn(value.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.0.as_str()
            }
        }
    };
}

ngsi_ld_urn_id!(SnapshotId, SnapshotIdParseError, compact_classes::SNAPSHOT);
ngsi_ld_urn_id!(EntityMapId, EntityMapIdParseError, compact_classes::ENTITY_MAP);
ngsi_ld_urn_id!(EntityTypeListId, EntityTypeListIdParseError, compact_classes::ENTITY_TYPE_LIST);
ngsi_ld_urn_id!(AttributeListId, AttributeListIdParseError, compact_classes::ATTRIBUTE_LIST);
ngsi_ld_urn_id!(NotificationId, NotificationIdParseError, compact_classes::NOTIFICATION);
ngsi_ld_urn_id!(ContextSourceId, ContextSourceIdParseError, compact_classes::CONTEXT_SOURCE_IDENTITY);
ngsi_ld_urn_id!(SubscriptionId, SubscriptionIdParseError, compact_classes::SUBSCRIPTION);
ngsi_ld_urn_id!(
    ContextSourceRegistrationId,
    ContextSourceRegistrationIdParseError,
    compact_classes::CONTEXT_SOURCE_REGISTRATION
);
ngsi_ld_urn_id!(HealthCheckId, HealthCheckIdParseError, "HealthCheck");
ngsi_ld_urn_id!(ComponentReportListId, ComponentReportListIdParseError, "ComponentReportList");
ngsi_ld_urn_id!(JsonLdContextId, JsonLdContextIdParseError, "JsonLdContext");

/// The namespace every content-derived [`JsonLdContextId`] is a version 5 UUID
/// in (RFC 9562 section 5.5).
///
/// Generated once and never to be changed. Changing it would not corrupt an
/// identifier already handed out, since a derived identifier is only ever
/// compared with the one the same content derives next; it would only stop new
/// derivations from meeting the entries stored under the old namespace, so
/// equal content would no longer share one entry until those entries are gone.
const IMPLICIT_CONTEXT_NAMESPACE: Uuid = Uuid::from_u128(0x85e3_3eb6_38dc_40ec_8e0a_4fc1_7ba5_0889);

/// The namespace every queued [`NotificationId`] is a version 5 UUID in (RFC 9562
/// section 5.5).
///
/// Generated once and never to be changed: a different namespace would give a
/// notification still queued across the change a new `id` on its next attempt,
/// which is the repeat the derivation exists to let an endpoint recognise.
const QUEUED_NOTIFICATION_NAMESPACE: Uuid = Uuid::from_u128(0x3b1f_8d52_6c47_4e9a_a1d3_5f20_9b7c_e648);

/// The local-id marker of a subscription this broker hands to a peer.
const FORWARDED_SUBSCRIPTION_MARKER: &str = "forwarded-";

impl SubscriptionId {
    /// Mint the identifier of a subscription this broker hands to a peer: a
    /// companion or a forwarded copy.
    ///
    /// The marker sits inside the one local id (`forwarded-<uuid>`) rather than
    /// in a segment of its own, so the identifier keeps the single colon-free
    /// local id every broker-minted identifier has. The broker finds the
    /// subscription a copy stands for by its route and mapping records, never by
    /// parsing this marker. The marker tells a human reading a peer's subscription
    /// list where the subscription came from, and the broker whether the peer kept
    /// the identifier or assigned another.
    ///
    /// # Errors
    ///
    /// Never in practice, for the reason [`SubscriptionId::mint`] gives.
    pub fn mint_forwarded() -> Result<SubscriptionId, SubscriptionIdParseError> {
        SubscriptionId::forwarded_around(Uuid::new_v4())
    }

    /// What every identifier [`SubscriptionId::mint_forwarded`] mints begins
    /// with, a random version 4 UUID in its hyphenated form following it: for a
    /// store that mints one for each of many rows in one statement, and to tell a
    /// minted identifier from one a peer assigned.
    #[must_use]
    pub fn forwarded_prefix() -> String {
        format!("urn:ngsi-ld:{}:{FORWARDED_SUBSCRIPTION_MARKER}", SubscriptionId::KIND)
    }

    /// The forwarded-subscription identifier whose local id carries `uuid`.
    fn forwarded_around(uuid: Uuid) -> Result<SubscriptionId, SubscriptionIdParseError> {
        SubscriptionId::around_local_id(&format!("{FORWARDED_SUBSCRIPTION_MARKER}{}", uuid.hyphenated()))
    }
}

impl NotificationId {
    /// The identifier of the notification a queued delivery owes `subscription`
    /// for the change at `ordinal` of the write `write`.
    ///
    /// Every attempt of one queued notification derives the same identifier, so
    /// an endpoint that receives it twice can tell the second is a repeat. The
    /// identifier is the version 5 UUID, in [`QUEUED_NOTIFICATION_NAMESPACE`],
    /// of the 16 bytes of `write`, the 4 big-endian bytes of `ordinal` and the
    /// text of `subscription`; the two fixed-width values come first, so no two
    /// distinct triples share a name. Two Subscriptions matching one change, and
    /// two changes of one write, therefore get different identifiers.
    ///
    /// A version 5 UUID hashes with SHA-1, which does not resist a deliberate
    /// collision. The identifier names no secret and gates nothing: it only lets
    /// an endpoint recognise a repeat.
    ///
    /// # Errors
    ///
    /// Never in practice, for the reason [`NotificationId::mint`] gives.
    pub fn queued(write: Uuid, ordinal: u32, subscription: &Identifier) -> Result<NotificationId, NotificationIdParseError> {
        let mut name = Vec::with_capacity(20 + subscription.as_str().len());
        name.extend_from_slice(write.as_bytes());
        name.extend_from_slice(&ordinal.to_be_bytes());
        name.extend_from_slice(subscription.as_str().as_bytes());
        NotificationId::around_uuid(Uuid::new_v5(&QUEUED_NOTIFICATION_NAMESPACE, &name))
    }
}

impl JsonLdContextId {
    /// The identifier a stored `@context` document derives from its content.
    ///
    /// An `ImplicitlyCreated` entry (clause 5.13.1) is a document the broker
    /// hosts on its own initiative, so equal documents share one entry: the
    /// identifier is the version 5 UUID of `canonical_document` in
    /// [`IMPLICIT_CONTEXT_NAMESPACE`]. The caller hands the RFC 8785 canonical
    /// form of the document, so neither formatting, key order nor number
    /// spelling changes the identifier, while the order of an `@context` array,
    /// which JSON-LD processes in order, does.
    ///
    /// A version 5 UUID hashes with SHA-1, which does not resist a deliberate
    /// collision. The identifier is not a security boundary: an entry is shared
    /// only after its stored content is compared, so a collision can cost the
    /// sharing and never merge two documents.
    ///
    /// # Errors
    ///
    /// Never in practice, for the reason [`JsonLdContextId::mint`] gives.
    pub fn content_derived(canonical_document: &[u8]) -> Result<JsonLdContextId, JsonLdContextIdParseError> {
        JsonLdContextId::around_uuid(Uuid::new_v5(&IMPLICIT_CONTEXT_NAMESPACE, canonical_document))
    }

    /// The identifier as the IRI a JSON-LD processor names a context by.
    ///
    /// A URN is an IRI (IETF RFC 3987 section 2), so the conversion succeeds for
    /// every identifier of this kind.
    ///
    /// # Errors
    ///
    /// Never in practice: the IRI grammar admits every URN this type holds.
    pub fn to_iri(&self) -> Result<IriBuf, InvalidIri<String>> {
        IriBuf::new(self.to_string())
    }
}

/// Identifier generated for a snapshot status notification.
///
/// Snapshot notification identifiers are broker-generated values, so retaining
/// their UUID rather than reparsing a string makes construction infallible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Display)]
#[display("{NGSI_LD_URN_PREFIX}{}:{_0}", compact_classes::SNAPSHOT_NOTIFICATION)]
pub struct SnapshotNotificationId(#[serde(serialize_with = "serialize_snapshot_notification_uuid")] Uuid);

impl SnapshotNotificationId {
    /// Mint a fresh identifier around a random (RFC 9562 version 4) UUID.
    ///
    /// A status notification is a low-volume, client-visible resource, so its
    /// identifier carries no information (see the module documentation).
    #[must_use]
    pub fn mint() -> SnapshotNotificationId {
        SnapshotNotificationId(Uuid::new_v4())
    }

    /// Create an identifier from the UUID generated for a notification.
    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> SnapshotNotificationId {
        SnapshotNotificationId(uuid)
    }

    /// Borrow the UUID that uniquely identifies this notification.
    #[must_use]
    pub const fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

/// Serialize the UUID payload with the snapshot-notification URN prefix.
fn serialize_snapshot_notification_uuid<S>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.collect_str(&SnapshotNotificationId::from_uuid(*uuid))
}

#[cfg(test)]
mod tests {
    use crate::{
        identifier::Identifier,
        identifier_length::IdentifierTooLong,
        ngsi_ld_urn::{
            AttributeListId,
            ComponentReportListId,
            ContextSourceId,
            ContextSourceIdParseError,
            ContextSourceRegistrationId,
            EntityMapId,
            EntityTypeListId,
            HealthCheckId,
            JsonLdContextId,
            JsonLdContextIdParseError,
            NgsiLdUrnError,
            NotificationId,
            NotificationIdParseError,
            SnapshotId,
            SnapshotIdParseError,
            SnapshotNotificationId,
            SubscriptionId,
            ngsi_ld_identifier,
            ngsi_ld_urn,
        },
    };
    use proptest::prelude::*;
    use sonic_rs::error::Category;
    use urn_rs::{Urn, urn};
    use uuid::{Uuid, Version};

    /// The UUID a minted identifier carries after its kind prefix.
    fn embedded_uuid(identifier: &str, prefix: &str) -> Uuid {
        let local_id = identifier.strip_prefix(prefix).expect("the identifier carries its kind prefix");
        Uuid::parse_str(local_id).expect("the local id is a hyphenated UUID")
    }

    fn subscription(local_id: &str) -> Identifier {
        format!("urn:ngsi-ld:Subscription:{local_id}").parse().expect("a subscription identifier")
    }

    #[test]
    fn a_json_ld_context_identifier_of_the_right_kind_is_accepted() {
        let raw = "urn:ngsi-ld:JsonLdContext:2fc7f63e-9213-4821-8720-65b9a404df6f";
        let id: JsonLdContextId = raw.parse().expect("a JsonLdContext identifier");
        pretty_assertions::assert_eq!(id.to_string(), raw);
    }

    #[test]
    fn a_json_ld_context_identifier_with_an_empty_local_id_is_refused() {
        pretty_assertions::assert_eq!("urn:ngsi-ld:JsonLdContext:".parse::<JsonLdContextId>(), Err(JsonLdContextIdParseError::EmptyId));
    }

    #[test]
    fn a_json_ld_context_identifier_with_a_colon_in_its_local_id_is_refused() {
        pretty_assertions::assert_eq!(
            "urn:ngsi-ld:JsonLdContext:a:b".parse::<JsonLdContextId>(),
            Err(JsonLdContextIdParseError::ExtraColonInSuffix)
        );
    }

    /// RFC 8141 section 3.1 compares `urn` and the NID case-insensitively, and
    /// the URN parser folds them to lowercase, so a typed identifier only ever
    /// holds the lowercase prefix Annex A.3 asks for.
    #[test]
    fn a_non_canonical_prefix_spelling_reads_as_the_canonical_identifier() {
        let folded: JsonLdContextId = "URN:NGSI-LD:JsonLdContext:x".parse().expect("the prefix compares case-insensitively");
        pretty_assertions::assert_eq!(folded.to_string(), "urn:ngsi-ld:JsonLdContext:x");
    }

    #[test]
    fn a_url_is_not_a_json_ld_context_identifier() {
        assert!(matches!(
            "https://example.org/ctx.jsonld".parse::<JsonLdContextId>(),
            Err(JsonLdContextIdParseError::InvalidUrn(_))
        ));
    }

    #[test]
    fn the_same_content_derives_the_same_version_5_identifier() {
        let document = br#"{"@context":{"a":"https://e.org/a","b":"https://e.org/b"}}"#;
        let first = JsonLdContextId::content_derived(document).expect("a derived identifier");
        let second = JsonLdContextId::content_derived(document).expect("a derived identifier");
        pretty_assertions::assert_eq!(first, second);
        pretty_assertions::assert_eq!(embedded_uuid(first.as_ref(), "urn:ngsi-ld:JsonLdContext:").get_version(), Some(Version::Sha1));
    }

    #[test]
    fn a_different_content_derives_a_different_identifier() {
        let first = JsonLdContextId::content_derived(br#"{"@context":{"a":"https://e.org/a"}}"#).expect("a derived identifier");
        let second = JsonLdContextId::content_derived(br#"{"@context":{"a":"https://e.org/b"}}"#).expect("a derived identifier");
        assert_ne!(first, second);
    }

    /// A change to the namespace constant would split equal documents into
    /// two entries, so the identifier one known document derives is pinned.
    #[test]
    fn the_derivation_namespace_is_stable() {
        let id = JsonLdContextId::content_derived(br#"{"@context":{}}"#).expect("a derived identifier");
        let expected = Uuid::new_v5(
            &Uuid::parse_str("85e33eb6-38dc-40ec-8e0a-4fc17ba50889").expect("the namespace literal"),
            br#"{"@context":{}}"#,
        );
        pretty_assertions::assert_eq!(id.to_string(), format!("urn:ngsi-ld:JsonLdContext:{expected}"));
    }

    /// The name is the 16 bytes of the write, the ordinal as four big-endian
    /// bytes and the Subscription's text.
    #[test]
    fn the_queued_notification_namespace_is_stable() {
        let id = NotificationId::queued(Uuid::nil(), 7, &subscription("a")).expect("a derived identifier");
        let mut name = Uuid::nil().as_bytes().to_vec();
        name.extend_from_slice(&7_u32.to_be_bytes());
        name.extend_from_slice(b"urn:ngsi-ld:Subscription:a");
        let namespace = Uuid::parse_str("3b1f8d52-6c47-4e9a-a1d3-5f209b7ce648").expect("the namespace literal");
        pretty_assertions::assert_eq!(id.to_string(), format!("urn:ngsi-ld:Notification:{}", Uuid::new_v5(&namespace, &name)));
    }

    /// The forwarded marker lives inside the one local id, so a forwarded
    /// subscription identifier still has no colon after its kind.
    #[test]
    fn a_forwarded_subscription_identifier_keeps_a_single_local_id() {
        let id = SubscriptionId::mint_forwarded().expect("a forwarded identifier").to_string();
        pretty_assertions::assert_eq!(SubscriptionId::forwarded_prefix(), "urn:ngsi-ld:Subscription:forwarded-");
        let local_id = id
            .strip_prefix(&SubscriptionId::forwarded_prefix())
            .expect("the forwarded marker opens the local id");
        pretty_assertions::assert_eq!(Uuid::parse_str(local_id).expect("a hyphenated UUID").get_version(), Some(Version::Random));
    }

    #[test]
    fn a_minted_snapshot_notification_identifier_carries_a_version_4_uuid() {
        pretty_assertions::assert_eq!(SnapshotNotificationId::mint().as_uuid().get_version(), Some(Version::Random));
    }

    /// RFC 8141 section 2: the r-, q- and f-components follow the
    /// namespace-specific string, so a colon in one is no part of the local id.
    #[test]
    fn a_component_after_the_local_id_leaves_the_local_id_as_it_is() {
        let id = SnapshotId::try_from(Urn::from(urn!("urn:ngsi-ld:Snapshot:abc?=at:noon"))).expect("a Snapshot identifier");
        pretty_assertions::assert_eq!(id.as_urn().q_component(), Some("at:noon"));
    }

    #[test]
    fn a_snapshot_notification_identifier_is_the_urn_of_its_uuid() {
        let uuid = Uuid::parse_str("123e4567-e89b-12d3-a456-426614174000").expect("valid UUID fixture");
        let id = SnapshotNotificationId::from_uuid(uuid);
        pretty_assertions::assert_eq!(id.to_string(), "urn:ngsi-ld:SnapshotNotification:123e4567-e89b-12d3-a456-426614174000");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&id).expect("serialisable identifier"),
            "\"urn:ngsi-ld:SnapshotNotification:123e4567-e89b-12d3-a456-426614174000\""
        );
    }

    #[test]
    fn a_queued_notification_derives_one_version_5_identifier_for_every_attempt() {
        let write = Uuid::from_u128(1);
        let first = NotificationId::queued(write, 3, &subscription("a")).expect("a derived identifier");
        let again = NotificationId::queued(write, 3, &subscription("a")).expect("a derived identifier");
        pretty_assertions::assert_eq!(first, again);
        pretty_assertions::assert_eq!(embedded_uuid(first.as_ref(), "urn:ngsi-ld:Notification:").get_version(), Some(Version::Sha1));
    }

    #[test]
    fn a_json_ld_context_identifier_is_bounded_like_every_identifier() {
        let prefix = "urn:ngsi-ld:JsonLdContext:";
        let at_limit = format!("{prefix}{}", "a".repeat(1024 - prefix.len()));
        pretty_assertions::assert_eq!(at_limit.parse::<JsonLdContextId>().map(|id| id.to_string()), Ok(at_limit.clone()));
        pretty_assertions::assert_eq!(
            format!("{at_limit}a").parse::<JsonLdContextId>(),
            Err(JsonLdContextIdParseError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    #[test]
    fn every_minted_kind_carries_its_prefix_and_a_version_4_uuid() {
        let minted: [(String, &str); 11] = [
            (SubscriptionId::mint().expect("mint").to_string(), "urn:ngsi-ld:Subscription:"),
            (
                ContextSourceRegistrationId::mint().expect("mint").to_string(),
                "urn:ngsi-ld:ContextSourceRegistration:",
            ),
            (SnapshotId::mint().expect("mint").to_string(), "urn:ngsi-ld:Snapshot:"),
            (EntityMapId::mint().expect("mint").to_string(), "urn:ngsi-ld:EntityMap:"),
            (NotificationId::mint().expect("mint").to_string(), "urn:ngsi-ld:Notification:"),
            (EntityTypeListId::mint().expect("mint").to_string(), "urn:ngsi-ld:EntityTypeList:"),
            (AttributeListId::mint().expect("mint").to_string(), "urn:ngsi-ld:AttributeList:"),
            (HealthCheckId::mint().expect("mint").to_string(), "urn:ngsi-ld:HealthCheck:"),
            (ComponentReportListId::mint().expect("mint").to_string(), "urn:ngsi-ld:ComponentReportList:"),
            (JsonLdContextId::mint().expect("mint").to_string(), "urn:ngsi-ld:JsonLdContext:"),
            (ContextSourceId::mint().expect("mint").to_string(), "urn:ngsi-ld:ContextSourceIdentity:"),
        ];
        for (identifier, prefix) in minted {
            pretty_assertions::assert_eq!(embedded_uuid(&identifier, prefix).get_version(), Some(Version::Random), "{identifier}");
            pretty_assertions::assert_eq!(identifier.parse::<Identifier>().map(|id| id.as_str().to_owned()), Ok(identifier.clone()));
        }
    }

    #[test]
    fn a_kind_and_a_local_id_build_the_urn_under_the_ngsi_ld_namespace() {
        pretty_assertions::assert_eq!(ngsi_ld_urn("Snapshot", "abc"), Ok(Urn::from(urn!("urn:ngsi-ld:Snapshot:abc"))));
        pretty_assertions::assert_eq!(
            ngsi_ld_urn("Snapshot", "a b"),
            Err(urn_rs::Error::InvalidNss),
            "a space is no namespace-specific string character"
        );
    }

    /// The kind is the whole first segment of the namespace-specific string,
    /// matched case-sensitively, in the `ngsi-ld` namespace only.
    #[test]
    fn a_urn_of_another_namespace_or_kind_is_the_wrong_constant() {
        for other in [
            urn!("urn:example:Snapshot:abc"),
            urn!("urn:ngsi-ld:SnapshotList:abc"),
            urn!("urn:ngsi-ld:snapshot:abc"),
            urn!("urn:ngsi-ld:EntityMap:abc"),
        ] {
            pretty_assertions::assert_eq!(SnapshotId::try_from(Urn::from(other)), Err(SnapshotIdParseError::WrongConstant));
        }
        for other in ["urn:ngsi-ld:Context:x", "urn:ngsi-ld:jsonldcontext:x"] {
            pretty_assertions::assert_eq!(other.parse::<JsonLdContextId>(), Err(JsonLdContextIdParseError::WrongConstant), "{other}");
        }
        pretty_assertions::assert_eq!("urn:ngsi-ld:Snapshot:x".parse::<NotificationId>(), Err(NotificationIdParseError::WrongConstant));
        pretty_assertions::assert_eq!(
            "urn:ngsi-ld:Notification:x".parse::<ContextSourceId>(),
            Err(ContextSourceIdParseError::WrongConstant)
        );
    }

    #[test]
    fn a_queued_notification_identifier_changes_with_each_component_of_its_name() {
        let identifiers = [
            (Uuid::from_u128(1), 0, "a"),
            (Uuid::from_u128(2), 0, "a"),
            (Uuid::from_u128(1), 1, "a"),
            (Uuid::from_u128(1), 0, "b"),
        ]
        .map(|(write, ordinal, local)| NotificationId::queued(write, ordinal, &subscription(local)).expect("a derived identifier"));
        for (index, first) in identifiers.iter().enumerate() {
            for second in identifiers.iter().skip(index + 1) {
                assert_ne!(first, second);
            }
        }
    }

    #[test]
    fn a_typed_identifier_is_a_json_string_spelled_as_its_urn() {
        let id: EntityMapId = "urn:ngsi-ld:EntityMap:test".parse().expect("an EntityMap identifier");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&id).expect("serialises"), "\"urn:ngsi-ld:EntityMap:test\"");
        let refused = sonic_rs::from_str::<EntityMapId>("\"urn:ngsi-ld:Snapshot:x\"").expect_err("another kind");
        pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched);
    }

    /// Each type's own kind, as a literal, parses back as written.
    macro_rules! assert_parses_its_own_kind {
        ($($kind:ty => $literal:literal),+ $(,)?) => {
            $(
                let raw = concat!("urn:ngsi-ld:", $literal, ":t1");
                pretty_assertions::assert_eq!(raw.parse::<$kind>().map(|id| id.to_string()), Ok(raw.to_owned()), "{}", stringify!($kind));
                pretty_assertions::assert_eq!(<$kind>::KIND, $literal);
            )+
        };
    }

    #[test]
    fn every_identifier_type_parses_its_own_kind() {
        assert_parses_its_own_kind!(
            SnapshotId => "Snapshot",
            EntityMapId => "EntityMap",
            EntityTypeListId => "EntityTypeList",
            AttributeListId => "AttributeList",
            NotificationId => "Notification",
            ContextSourceId => "ContextSourceIdentity",
            SubscriptionId => "Subscription",
            ContextSourceRegistrationId => "ContextSourceRegistration",
            HealthCheckId => "HealthCheck",
            ComponentReportListId => "ComponentReportList",
            JsonLdContextId => "JsonLdContext",
        );
    }

    /// Mint `$minted` as a `$kind` identifier and require it to parse back to
    /// itself.
    macro_rules! assert_reads_back {
        ($kind:ty, $minted:expr) => {{
            let minted: $kind = $minted.expect(concat!("a ", stringify!($kind), " is minted"));
            let reparsed = minted.to_string().parse::<$kind>();
            pretty_assertions::assert_eq!(reparsed, Ok(minted), "{}", stringify!($kind));
        }};
    }

    /// Every kind mints around `uuid` an identifier that reads back, and a
    /// stored `@context`'s identifier is the IRI of its URN.
    fn every_kind_reads_back_around(uuid: Uuid) {
        assert_reads_back!(SnapshotId, SnapshotId::around_uuid(uuid));
        assert_reads_back!(EntityMapId, EntityMapId::around_uuid(uuid));
        assert_reads_back!(EntityTypeListId, EntityTypeListId::around_uuid(uuid));
        assert_reads_back!(AttributeListId, AttributeListId::around_uuid(uuid));
        assert_reads_back!(NotificationId, NotificationId::around_uuid(uuid));
        assert_reads_back!(ContextSourceId, ContextSourceId::around_uuid(uuid));
        assert_reads_back!(SubscriptionId, SubscriptionId::around_uuid(uuid));
        assert_reads_back!(SubscriptionId, SubscriptionId::forwarded_around(uuid));
        assert_reads_back!(ContextSourceRegistrationId, ContextSourceRegistrationId::around_uuid(uuid));
        assert_reads_back!(HealthCheckId, HealthCheckId::around_uuid(uuid));
        assert_reads_back!(ComponentReportListId, ComponentReportListId::around_uuid(uuid));
        assert_reads_back!(JsonLdContextId, JsonLdContextId::around_uuid(uuid));
        assert_reads_back!(JsonLdContextId, JsonLdContextId::content_derived(uuid.as_bytes()));
        pretty_assertions::assert_eq!(
            JsonLdContextId::around_uuid(uuid)
                .expect("a minted identifier")
                .to_iri()
                .map(|iri| iri.as_str().to_owned())
                .ok(),
            Some(format!("urn:ngsi-ld:JsonLdContext:{}", uuid.hyphenated()))
        );
    }

    #[test]
    fn every_kind_mints_an_identifier_that_reads_back_for_the_nil_and_the_max_uuid() {
        every_kind_reads_back_around(Uuid::nil());
        every_kind_reads_back_around(Uuid::max());
    }

    proptest! {
        #[test]
        fn every_kind_mints_an_identifier_that_reads_back_for_any_uuid(uuid in any::<u128>().prop_map(Uuid::from_u128)) {
            every_kind_reads_back_around(uuid);
        }
    }

    #[test]
    fn a_typed_identifier_is_the_identifier_of_its_urn() {
        let id: SnapshotId = "urn:ngsi-ld:Snapshot:abc".parse().expect("a Snapshot identifier");
        pretty_assertions::assert_eq!(Identifier::from(id).as_str(), "urn:ngsi-ld:Snapshot:abc");
    }

    /// `urn:ngsi-ld:Snapshot:` takes 21 octets.
    #[test]
    fn an_ngsi_ld_identifier_past_the_identifier_limit_is_too_long() {
        pretty_assertions::assert_eq!(
            ngsi_ld_identifier("Snapshot", &"a".repeat(1024 - 21 + 1)),
            Err(NgsiLdUrnError::TooLong(IdentifierTooLong { length: 1025 }))
        );
        pretty_assertions::assert_eq!(ngsi_ld_identifier("Snapshot", &"a".repeat(1024 - 21)).map(|id| id.as_str().len()), Ok(1024));
    }
}
