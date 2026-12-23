//! The name a vocabulary term keys its group by.
//!
//! A `VocabProperty` is recorded by the IRIs of its terms, and only the request
//! context knows what a read writes in their place. A term is keyed by its IRI
//! ([`crate::group_key_form`]) until another value of the same period is found
//! to read as its name does. The two are then one group, whose aggregate is over
//! the instances of both, so such a term comes with its name
//! ([`TermNames`]) and is keyed on that text like any other value.

use crate::{
    group_key_form::{GroupKeyForm, value_key_form},
    group_key_text::value_key_text,
    value_text::value_text,
};
use andromeda_ngsi_ld_query::temporal::grouping::term_names::TermNames;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    cast::cast,
    literal::int_literal,
    pg_array::{array_position, array_subscript, text_array},
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Func, IntoIden, SimpleExpr};

/// What the value of one attribute history row keys its group by.
pub(crate) struct ValueKeyColumns {
    /// The text of the key.
    pub(crate) text: SimpleExpr,
    /// The form the text is answered in.
    pub(crate) form: SimpleExpr,
}

impl ValueKeyColumns {
    /// The key of the row under `row`, a vocabulary term among `names` keyed by
    /// its name.
    pub(crate) fn of(row: impl IntoIden, names: &TermNames) -> ValueKeyColumns {
        let row: DynIden = row.into_iden();
        let (text, form) = (value_key_text(row.clone()), value_key_form(row.clone()));
        if names.is_empty() {
            return ValueKeyColumns { text, form };
        }
        let name = || term_name(&row, names);
        ValueKeyColumns {
            text: Func::coalesce([name(), text]).into(),
            form: CaseStatement::new()
                .case(name().is_not_null(), GroupKeyForm::Text.literal())
                .finally(form)
                .into(),
        }
    }
}

/// The name `names` gives the vocabulary term the row under `row` holds, SQL
/// `NULL` for a term it gives none and for every other value.
fn term_name(row: &DynIden, names: &TermNames) -> SimpleExpr {
    let (terms, texts): (Vec<&str>, Vec<&str>) = names.iter().map(|named| (named.term.as_str(), named.name.as_str())).unzip();
    let is_a_term = Expr::col((row.clone(), AttributeHistory::AttributeKind)).eq(int_literal(i64::from(AttributeKind::VocabProperty.code())));
    let position = array_position(cast(text_array(&terms), PostgresType::TextArray), value_text(row.clone()));
    CaseStatement::new()
        .case(is_a_term, array_subscript(cast(text_array(&texts), PostgresType::TextArray), position))
        .into()
}

#[cfg(test)]
mod tests {
    use crate::group_key_term::ValueKeyColumns;
    use andromeda_ngsi_ld_query::temporal::grouping::term_names::{TermName, TermNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query, SelectStatement};

    /// The key of a row, `names` being the terms keyed by their name.
    fn keyed(names: &TermNames) -> SelectStatement {
        let ValueKeyColumns { text, form } = ValueKeyColumns::of(Alias::new("ahk0"), names);
        Query::select().expr(text).expr(form).to_owned()
    }

    #[test]
    fn a_term_without_a_name_is_keyed_by_its_iri() {
        assert_statement_snapshot!("group-key-term-a-term-without-a-name-is-keyed-by-its-iri", keyed(&TermNames::default()));
    }

    /// A named term is keyed as the String of that text is: on the text, in the
    /// form of a text.
    #[test]
    fn a_named_term_is_keyed_by_its_name() {
        let names = TermNames::from_iter(
            [
                ("https://example.com/zones/north", "north"),
                ("https://example.com/red", "https://example.com/red"),
            ]
            .map(|(term, name)| TermName {
                term: term.parse().expect("a name"),
                name: name.to_owned(),
            }),
        );
        assert_statement_snapshot!("group-key-term-a-named-term-is-keyed-by-its-name", keyed(&names));
    }
}
