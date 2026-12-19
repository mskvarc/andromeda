//! The tenant identifier the broker keys every request by (ETSI GS CIM 009 clause 6.3.14).

use crate::identifier_length::IDENTIFIER_BYTE_LIMIT;
use andromeda_ngsi_ld_vocabulary::urn_namespace::NGSI_LD_URN_PREFIX;
use derive_more::Display;
use serde::{Deserialize, Serialize};
use static_regular_grammar::RegularGrammar;
use std::str::FromStr;

/// The kind of the identifier a tenant resource is exposed under,
/// `urn:ngsi-ld:Tenant:{tenantName}` (Annex A.3).
pub const TENANT_KIND: &str = "Tenant";

/// The octets `urn:ngsi-ld:Tenant:` takes ahead of the name in a tenant's
/// identifier, which are the NGSI-LD URN prefix and the kind followed by its
/// `:`.
const TENANT_ID_PREFIX_LEN: usize = NGSI_LD_URN_PREFIX.len() + TENANT_KIND.len() + 1;

/// The greatest length, in UTF-8 octets, a tenant name may have.
///
/// Clause 6.3.14 types the tenant as a String and sets no length, so this is
/// Andromeda's own bound. The registry keeps every name under a unique B-tree
/// index, which is the storage reason [`IDENTIFIER_BYTE_LIMIT`] exists for, and
/// a tenant resource is exposed as `urn:ngsi-ld:Tenant:` followed by its name,
/// an identifier held to that same limit. The bound is the identifier limit
/// less that prefix, so the identifier of every admissible tenant fits it. The
/// tenant's database name sets no bound: it is derived with a hash suffix that
/// always fits PostgreSQL's identifier limit.
pub const TENANT_NAME_BYTE_LIMIT: usize = IDENTIFIER_BYTE_LIMIT - TENANT_ID_PREFIX_LEN;

/// Grammar-validated tenant label (FIWARE convention).
///
/// Matches `[A-Za-z_][A-Za-z0-9_-]*` via ABNF. Length is bounded separately
/// by [`TenantName`] since ABNF regular grammars cannot cheaply encode
/// upper bounds.
#[derive(RegularGrammar, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[grammar(
    file = "grammar/.generated/tenant.abnf",
    sized(TenantLabelBuf, derive(Debug, Display, PartialEq, Eq, PartialOrd, Ord, Hash))
)]
struct TenantLabel(str);

/// Error returned when a tenant identifier fails validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidTenantName {
    /// Input is empty or violates the tenant character grammar.
    #[error("tenant name must match [A-Za-z_][A-Za-z0-9_-]*")]
    InvalidSyntax,
    /// Input is longer than [`TENANT_NAME_BYTE_LIMIT`].
    #[error("a tenant name of {length} bytes exceeds the {TENANT_NAME_BYTE_LIMIT} bytes a tenant name may occupy")]
    TooLong {
        /// The length of the refused name, in UTF-8 octets.
        length: usize,
    },
}

/// A validated tenant identifier.
///
/// Combines the ABNF grammar check with [`TENANT_NAME_BYTE_LIMIT`], so the
/// name fits the registry's unique index and the identifier the tenant is
/// exposed under fits [`IDENTIFIER_BYTE_LIMIT`].
#[derive(Clone, Debug, Eq, PartialEq, Hash, Display, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TenantName(TenantLabelBuf);

impl TenantName {
    /// Return the tenant name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

// Validating parser: the ABNF grammar check and the length bound are what make
// the newtype worth having, and no derive expresses a fallible parse.
impl FromStr for TenantName {
    type Err = InvalidTenantName;

    fn from_str(value: &str) -> Result<TenantName, InvalidTenantName> {
        let length = value.len();
        if length > TENANT_NAME_BYTE_LIMIT {
            return Err(InvalidTenantName::TooLong { length });
        }
        let label = TenantLabelBuf::new(value.to_string()).map_err(|_| InvalidTenantName::InvalidSyntax)?;
        Ok(TenantName(label))
    }
}

// Parsing lives in `FromStr` so borrowed call sites do not allocate twice; this
// adapter exists only because `#[serde(try_from = "String")]` requires it.
impl TryFrom<String> for TenantName {
    type Error = InvalidTenantName;

    fn try_from(value: String) -> Result<TenantName, InvalidTenantName> {
        value.parse()
    }
}

// `derive_more::Into` would yield `From<TenantName> for TenantLabelBuf`, one
// step short of the `String` that `#[serde(into = "String")]` requires.
impl From<TenantName> for String {
    fn from(value: TenantName) -> String {
        value.0.into_string()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        identifier_length::{IDENTIFIER_BYTE_LIMIT, IdentifierTooLong},
        ngsi_ld_urn::{NgsiLdUrnError, ngsi_ld_identifier},
        tenant::{InvalidTenantName, TENANT_KIND, TENANT_NAME_BYTE_LIMIT, TenantName},
    };
    use sonic_rs::error::Category;

    #[test]
    fn a_tenant_name_follows_its_grammar_through_every_entry_point() {
        for row in ["tenant1", "_internal", "A_B", "Tenant9", "tenant-a", "a", "_"] {
            pretty_assertions::assert_eq!(row.parse::<TenantName>().map(|name| name.as_str().to_owned()), Ok(row.to_owned()), "{row:?}");
            pretty_assertions::assert_eq!(
                TenantName::try_from(row.to_owned()).map(|name| name.as_str().to_owned()),
                Ok(row.to_owned()),
                "{row:?}"
            );
        }
        for row in ["", "1tenant", "-tenant", "a b", "a.b", "a:b", "tenant\n", "t\u{e9}n"] {
            pretty_assertions::assert_eq!(row.parse::<TenantName>(), Err(InvalidTenantName::InvalidSyntax), "{row:?}");
            pretty_assertions::assert_eq!(TenantName::try_from(row.to_owned()), Err(InvalidTenantName::InvalidSyntax), "{row:?}");
        }
    }

    #[test]
    fn the_longest_tenant_name_has_an_identifier_at_the_identifier_limit() {
        pretty_assertions::assert_eq!(
            ngsi_ld_identifier(TENANT_KIND, &"a".repeat(TENANT_NAME_BYTE_LIMIT)).map(|id| id.as_str().len()),
            Ok(IDENTIFIER_BYTE_LIMIT)
        );
        pretty_assertions::assert_eq!(
            ngsi_ld_identifier(TENANT_KIND, &"a".repeat(TENANT_NAME_BYTE_LIMIT + 1)),
            Err(NgsiLdUrnError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    #[test]
    fn a_tenant_name_at_the_limit_is_accepted() {
        let at_limit = format!("t{}", "a".repeat(TENANT_NAME_BYTE_LIMIT - 1));
        pretty_assertions::assert_eq!(at_limit.parse::<TenantName>().map(|tenant| tenant.as_str().len()), Ok(TENANT_NAME_BYTE_LIMIT));
    }

    /// The length is checked before the grammar, so an over-long value is
    /// refused for its length whatever it holds.
    #[test]
    fn an_over_long_value_breaking_the_grammar_is_refused_for_its_length() {
        let past_limit = format!("1{}", "a".repeat(TENANT_NAME_BYTE_LIMIT));
        pretty_assertions::assert_eq!(past_limit.parse::<TenantName>(), Err(InvalidTenantName::TooLong { length: 1006 }));
    }

    #[test]
    fn a_tenant_name_one_byte_past_the_limit_is_too_long() {
        pretty_assertions::assert_eq!(
            "a".repeat(TENANT_NAME_BYTE_LIMIT + 1).parse::<TenantName>(),
            Err(InvalidTenantName::TooLong {
                length: TENANT_NAME_BYTE_LIMIT + 1
            })
        );
    }

    #[test]
    fn a_tenant_name_is_a_json_string_spelled_as_written() {
        let name: TenantName = "acme".parse().expect("a tenant name");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&name).expect("serialises"), "\"acme\"");
        pretty_assertions::assert_eq!(String::from(name), "acme");
        let refused = sonic_rs::from_str::<TenantName>("\"1acme\"").expect_err("no tenant name");
        pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched);
    }
}
