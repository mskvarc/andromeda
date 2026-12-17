//! The storage bound on an NGSI-LD identifier or name.

use thiserror::Error;

/// The greatest length, in UTF-8 octets, an identifier or an NGSI-LD name may have.
///
/// IETF RFC 3986 and RFC 3987 set no length on a URI, and the clause 4.6.2
/// name grammar every attribute name, entity type name and reference shares
/// sets none on a name, so this is Andromeda's own bound. It exists because every such value is a key in a
/// B-tree index, and PostgreSQL refuses a B-tree entry larger than 2704 bytes
/// with SQLSTATE 54000 ("index row size exceeds btree maximum"), a failure
/// that would otherwise surface as an internal error on a request whose only
/// fault is its length. 1024 octets is chosen so that two identifiers fit one
/// key together, which the entity-map entries, the forwarded subscriptions and
/// the verbatim instance claims all index on. Refusing the value here answers
/// the request as bad input before anything reaches the store.
///
/// The count is in octets rather than characters because that is what the
/// index entry occupies: a non-ASCII IRI (clause 3.1 NOTE 2) reaches the
/// bound in fewer characters than an ASCII one.
pub const IDENTIFIER_BYTE_LIMIT: usize = 1024;

/// An identifier or name longer than [`IDENTIFIER_BYTE_LIMIT`].
#[derive(Clone, Copy, Debug, Eq, Error, Hash, PartialEq)]
#[error("an identifier of {length} bytes exceeds the {IDENTIFIER_BYTE_LIMIT} bytes an identifier may occupy")]
pub struct IdentifierTooLong {
    /// The length of the refused value, in UTF-8 octets.
    pub length: usize,
}

impl IdentifierTooLong {
    /// Check `value` against [`IDENTIFIER_BYTE_LIMIT`].
    ///
    /// # Errors
    ///
    /// Returns [`IdentifierTooLong`] carrying the value's length when it is
    /// longer than the limit.
    pub const fn check(value: &str) -> Result<(), IdentifierTooLong> {
        let length = value.len();
        if length > IDENTIFIER_BYTE_LIMIT {
            return Err(IdentifierTooLong { length });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::identifier_length::IdentifierTooLong;

    /// `\u{e9}` takes two octets, so 512 of them reach the bound and 513 pass it.
    #[test]
    fn the_bound_admits_1024_octets_and_refuses_the_next() {
        for (row, expected) in [
            ("a".repeat(1024), Ok(())),
            ("a".repeat(1025), Err(IdentifierTooLong { length: 1025 })),
            ("\u{e9}".repeat(512), Ok(())),
            ("\u{e9}".repeat(513), Err(IdentifierTooLong { length: 1026 })),
        ] {
            pretty_assertions::assert_eq!(IdentifierTooLong::check(&row), expected, "{} octets", row.len());
        }
    }
}
