//! The parts held here of Entities that Context Sources answered a split query
//! with, as far as the query selects them (clause 5.7.4.4).
//!
//! The clause puts an Entity together from what the sources answer and "all the
//! Entities found locally, that meet all of the following conditions", its
//! identifier and its Entity Types among them. An answered identifier therefore
//! names a part of the Entity here only where a selector of the query admits that
//! part: one recorded under another type is of no Entity the query is for, and
//! neither its instances nor its Scope decide a filter.

use crate::stage1::entity_conditions::selected_by_a_selector;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use andromeda_postgresql_query::history_source::{HistoryBranch, entity_rows::entity_rows};
use andromeda_postgresql_schema::current::{E, Entities};
use andromeda_postgresql_seaquery::pg_array::is_any_of;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use sea_query::{Condition, Expr, ExprTrait, Query, SimpleExpr};

/// Whether the Evolution under `e` is the part of one of `entity_ids` that a
/// selector of `compiled` admits, `types` keying the types they name.
pub(crate) fn selected_part_of(compiled: &CompiledTemporalQuery, types: &ResolvedNames<EntityTypeName>, entity_ids: &[Identifier]) -> Condition {
    Condition::all()
        .add(is_any_of(Expr::col((E, Entities::Id)), entity_ids.iter().map(Identifier::to_string)))
        .add_option(selected_by_a_selector(compiled, types))
}

/// Whether `branch` holds a part of the Entity `entity_id` that a selector of
/// `compiled` admits; `None` when the selectors admit every part.
#[must_use]
pub fn holds_a_selected_part(
    branch: &HistoryBranch,
    entity_id: SimpleExpr,
    compiled: &CompiledTemporalQuery,
    types: &ResolvedNames<EntityTypeName>,
) -> Option<SimpleExpr> {
    let selected = selected_by_a_selector(compiled, types)?;
    let part = Query::select()
        .expr(SimpleExpr::Constant(1.into()))
        .from(entity_rows(branch, E))
        .and_where(Expr::col((E, Entities::Id)).eq(entity_id))
        .cond_where(selected)
        .take();
    Some(Expr::exists(part))
}
