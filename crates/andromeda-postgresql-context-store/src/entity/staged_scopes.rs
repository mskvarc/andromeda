//! The Scopes one entity's search row is matched by and read back from.

use andromeda_ngsi_ld_lexicon::scope::path::ScopePath;
use andromeda_postgresql_encoding::array_literal::TextArrayLiteral;
use andromeda_postgresql_stored_values::stored_scope_path::StoredScopePath;

/// One entity's Scopes as its search row stores them (clause 4.18): the
/// `ltree` label paths a `scopeQ` is matched against and, at the same
/// positions, the Scopes as written, which is what reads back (clause 4.6.4
/// has the broker return the original content, and `Madrid` and `/Madrid`
/// share one label path).
///
/// Each list is bound as the array literal of its texts, which the entity
/// statements cast to the `scope_paths` `ltree[]` and the
/// `verbatim_scope_paths` `text[]` columns. Every element is quoted, so a
/// level spelled `NULL`, a clause 4.18 `ScopeLevel` like any other, reads as
/// that label and never as an SQL NULL element. An entity without a Scope
/// binds SQL NULL for both: no `scopeQ` matches it (clause 4.19), so it costs
/// the Scope index nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagedScopes(Option<ScopeLiterals>);

/// The two array literals of an entity holding at least one Scope.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScopeLiterals {
    /// The label paths, in `ltree` dot notation.
    label_paths: TextArrayLiteral,
    /// The Scopes as written.
    written: TextArrayLiteral,
}

impl StagedScopes {
    /// The stored form of `scopes`, in order.
    #[must_use]
    pub fn of(scopes: &[ScopePath]) -> StagedScopes {
        StagedScopes((!scopes.is_empty()).then(|| {
            let stored: Vec<StoredScopePath<'_>> = scopes.iter().map(StoredScopePath::from).collect();
            ScopeLiterals {
                label_paths: TextArrayLiteral::of(stored.iter().map(|scope| scope.label_path.as_str())),
                written: TextArrayLiteral::of(stored.iter().map(|scope| scope.written)),
            }
        }))
    }

    /// The array literal of the label paths a statement binds, `None` for an
    /// entity without a Scope.
    #[must_use]
    pub fn label_paths(&self) -> Option<&str> {
        self.0.as_ref().map(|literals| literals.label_paths.as_str())
    }

    /// The array literal of the written Scopes a statement binds, `None` for
    /// an entity without a Scope.
    #[must_use]
    pub fn written(&self) -> Option<&str> {
        self.0.as_ref().map(|literals| literals.written.as_str())
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::staged_scopes::StagedScopes;
    use andromeda_ngsi_ld_lexicon::scope::path::ScopePath;
    use pretty_assertions::assert_eq;

    fn scopes(raw: &[&str]) -> Vec<ScopePath> {
        raw.iter().map(|scope| scope.parse().expect("a valid scope")).collect()
    }

    #[test]
    fn each_scope_is_staged_as_its_label_path_and_as_written() {
        let staged = StagedScopes::of(&scopes(&["/root/a", "Madrid"]));
        assert_eq!(staged.label_paths(), Some(r#"{"root.a","Madrid"}"#));
        assert_eq!(staged.written(), Some(r#"{"/root/a","Madrid"}"#));
    }

    /// An unquoted `NULL` element of an array literal is SQL NULL, while
    /// clause 4.18 makes `NULL` a level like any other.
    #[test]
    fn a_level_spelled_null_is_staged_as_quoted_text() {
        let staged = StagedScopes::of(&scopes(&["/NULL/a", "NULL"]));
        assert_eq!(staged.label_paths(), Some(r#"{"NULL.a","NULL"}"#));
        assert_eq!(staged.written(), Some(r#"{"/NULL/a","NULL"}"#));
    }

    /// The search row keeps no NULL list beside a non-NULL one and no empty
    /// list, so an entity without a Scope stages two NULLs.
    #[test]
    fn no_scope_is_staged_as_two_nulls() {
        let staged = StagedScopes::of(&[]);
        assert!(staged.label_paths().is_none());
        assert!(staged.written().is_none());
    }
}
