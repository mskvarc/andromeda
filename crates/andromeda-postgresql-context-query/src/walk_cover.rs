//! The census gate of a gated page whose full walk visits few enough members
//! that its trailing reads cost more than walking the whole selection.
//!
//! A trailing read's candidates can hold Entities of types outside the
//! selection, which the read looks up only to drop: the box hits of a
//! `GeoProperty` other than `location` are instance rows of every type, each
//! tested for the selection's types after the spatial index yields it. Among
//! 510 000 located Entities of other types, the 2 000 Entities of one type in a
//! box holding 22 of them read 42 319 box hits that way, 160 ms, where probing
//! every member costs about a microsecond each. When the census counts the
//! selection's types at no more than the members the page's walks may visit,
//! the page skips its trailing reads and its full walk probes every member.
//!
//! The census counts each Entity once for each of the types it carries, and an
//! expired Entity until the expiry sweep deletes it, so it never counts fewer
//! members than the selection holds. The gate is one scalar comparison,
//! tested before the trailing reads open and again before the full walk, so a
//! selection within the budget never reads a candidate.

use crate::{
    census_total::{census_count, covering_type_keys},
    gated_page::PageSource,
};
use andromeda_postgresql_seaquery::scalar_subquery::scalar_subquery;
use sea_query::{ExprTrait, SelectStatement, SimpleExpr};

/// The census of a selection's types beside the most members a gated page
/// walks in full rather than read its trailing reads.
pub(crate) struct WalkCover {
    /// `SELECT COALESCE(SUM(…))` of the census rows of the selection's types,
    /// in the page's branch.
    members: SelectStatement,
    /// The most members the census may count for the full walk to answer in
    /// place of the trailing reads.
    budget: u64,
}

impl WalkCover {
    /// The census gate of the page `source` cuts, for at most `budget`
    /// members. `None` when a selector names no type or the wildcard, which
    /// the census cannot count, and when no selected type was ever recorded,
    /// which leaves the selection empty.
    pub(crate) fn of(source: &PageSource<'_>, budget: u64) -> Option<WalkCover> {
        let types = covering_type_keys(source.query, source.names).filter(|types| !types.is_empty())?;
        Some(WalkCover {
            members: census_count(&types, source.schema),
            budget,
        })
    }

    /// Holds when the census counts more members than the budget, so the
    /// trailing reads are tried.
    pub(crate) fn exceeded(&self) -> SimpleExpr {
        // clone: each gate reads the census in a scalar subquery of its own
        scalar_subquery(self.members.clone()).gt(self.budget)
    }

    /// Holds when the census counts no more members than the budget, so the
    /// full walk answers without the trailing reads.
    pub(crate) fn covered(&self) -> SimpleExpr {
        // clone: each gate reads the census in a scalar subquery of its own
        scalar_subquery(self.members.clone()).lte(self.budget)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_relations::EntityRelations,
        gated_page::PageSource,
        geo_page_fixtures::{first_page, names, sensors_within_square},
        walk_cover::WalkCover,
    };
    use andromeda_postgresql_query::{entity_row_refs::EntityRowRefs, geo_reference::ReferenceReading};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    /// The Sensors' census, key 3, against the budget, each side of it.
    #[test]
    fn the_cover_compares_the_census_of_the_selection_with_its_budget() {
        let query = sensors_within_square();
        let names = names();
        let window = first_page();
        let relations = EntityRelations::for_query(&query, &names.types, None);
        let rows = EntityRowRefs::unaliased(None);
        let source = PageSource {
            relations: &relations,
            schema: None,
            rows: &rows,
            query: &query,
            window: &window,
            names: &names,
            reading: ReferenceReading::Once,
        };
        let cover = WalkCover::of(&source, 2_200).expect("a selection by type");
        assert_statement_snapshot!(
            "walk-cover-the-cover-compares-the-census-of-the-selection-with-its-budget",
            Query::select()
                .expr_as(cover.exceeded(), Alias::new("exceeded"))
                .expr_as(cover.covered(), Alias::new("covered"))
                .take()
        );
    }
}
