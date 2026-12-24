//! Temporal queries: attribute history, instance paging, and aggregation (clause 4.5.19,
//! clause 5.7.x).

pub mod aggregation_period;
pub mod compiled;
pub mod continuation;
pub mod contributed_entities;
pub mod emptied_entity;
pub mod grouping;
pub mod history_delete;
pub mod instance_page;
pub mod instance_restriction;
pub mod instance_selection;
pub mod ordering;
pub mod owed_instances;
pub mod period_budget;
pub mod period_grid;
pub mod representation;
pub mod scope_standing;
pub mod source_answers;
pub mod time_interval_error;
pub mod window;
