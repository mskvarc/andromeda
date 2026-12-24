//! The instances of the part held here that another holder's version of them is
//! settled by, where every holder reads the filters over its own part (clauses
//! 4.5.5.3 and 5.7.4.4).

use crate::{history::of_named_datasets, returned_instances::instances_the_filters_keep};
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf},
    query_names::QueryNames,
};
use sea_query::Condition;

/// The rows under [`Ah`](crate::alias::Ah) of the Evolution `of` names that settle a version of
/// another holder: the ones the filters of `compiled` keep, since one they leave out
/// here displaces none elsewhere, and every one of a dataset the query does not
/// name, which the filters are not read over. `None` when the filters narrow
/// nothing, and every row settles.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn settling_versions(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
) -> Result<Option<Condition>, RenderError> {
    let kept = instances_the_filters_keep(branch, of, compiled, names)?;
    Ok(kept.map(|kept| {
        if compiled.instances.dataset_id_filter.is_empty() {
            kept
        } else {
            Condition::any().add(of_named_datasets(compiled).not()).add(kept)
        }
    }))
}
