//! What an `aggrGroupBy` value key is answered as, beside the text it groups
//! on.
//!
//! A group is a member of a JSON object, so one text names it. A single value
//! has the text every other read writes of it. A geometry, an object, a list,
//! a `languageMap` and several objects or terms have none: they are stored in
//! an encoding of the store or in expanded JSON-LD, and what a read writes of
//! them is JSON under the terms of the request context, which no statement
//! knows. Two of them may even read alike and be stored apart, and their
//! aggregates cannot be put together afterwards. Such a key is told apart here
//! and refused.
//!
//! The term of a `VocabProperty` is one text, compacted under the request
//! context once the group is read. It is stored as its IRI, which a String may
//! hold too and which that String is answered as, so the two are groups of
//! their own unless the term is keyed by its name ([`crate::group_key_term`]).

use crate::structured_json::structured_json;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    json_type::{JsonType, jsonb_type_is},
    literal::int_literal,
};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, IntoIden, SimpleExpr};

/// What the value keying one group is answered as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKeyForm {
    /// Its text as it is, or the reserved key of a value that has none.
    Text,
    /// The term the request context names its IRI by.
    Term,
    /// Nothing: no one text stands for it.
    Structured,
}

impl GroupKeyForm {
    /// The number the statement projects for the form.
    const fn code(self) -> i32 {
        match self {
            GroupKeyForm::Text => 0,
            GroupKeyForm::Term => 1,
            GroupKeyForm::Structured => 2,
        }
    }

    /// The form the statement projected `code` for; `None` for a number it
    /// projects for none.
    #[must_use]
    pub fn of_code(code: i32) -> Option<GroupKeyForm> {
        [GroupKeyForm::Text, GroupKeyForm::Term, GroupKeyForm::Structured]
            .into_iter()
            .find(|form| form.code() == code)
    }

    /// The form as the literal the statement projects.
    #[must_use]
    pub(crate) fn literal(self) -> SimpleExpr {
        int_literal(i64::from(self.code()))
    }
}

/// The form the value of the attribute history row under `row` is keyed in.
#[must_use]
pub(crate) fn value_key_form(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let column = |column: AttributeHistory| Expr::col((row.clone(), column));
    let json_is = |json_type: JsonType| jsonb_type_is(structured_json(row.clone()), json_type);
    let structured = column(AttributeHistory::ValueGeometry)
        .is_not_null()
        .or(json_is(JsonType::Object))
        .or(json_is(JsonType::Array));
    let term = column(AttributeHistory::AttributeKind).eq(int_literal(i64::from(AttributeKind::VocabProperty.code())));
    CaseStatement::new()
        .case(structured, GroupKeyForm::Structured.literal())
        .case(term, GroupKeyForm::Term.literal())
        .finally(GroupKeyForm::Text.literal())
        .into()
}

#[cfg(test)]
mod tests {
    use crate::group_key_form::{GroupKeyForm, value_key_form};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    #[test]
    fn a_projected_form_reads_back() {
        for form in [GroupKeyForm::Text, GroupKeyForm::Term, GroupKeyForm::Structured] {
            assert_eq!(GroupKeyForm::of_code(form.code()), Some(form));
        }
        assert_eq!(GroupKeyForm::of_code(3), None);
    }

    /// A geometry and every JSON object or array have no text of their own, a
    /// scalar held in a JSON literal has.
    #[test]
    fn a_value_that_is_not_one_text_is_told_apart() {
        let statement = Query::select().expr(value_key_form(Alias::new("ahk0"))).to_owned();
        assert_statement_snapshot!("group-key-form-a-value-that-is-not-one-text-is-told-apart", statement);
    }
}
