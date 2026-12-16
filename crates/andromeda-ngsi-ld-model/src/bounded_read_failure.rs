//! Why a request body read within its decode bounds is not read.
//!
//! The reading of an entity records its structure and its growing members
//! against the entity's value budget, each charged no more than the count of
//! the entity is certain to make of it. Once either part of the budget is
//! spent the entity is certain to be over its value limit (ETSI GS CIM 009
//! v1.9.1 clause 6.3.2), so the body is refused where the reading stops,
//! before anything is built from the part of it that was read.

use andromeda_ngsi_ld_representation::payload_budget::PayloadBudgetExceeded;
use thiserror::Error;

/// Why a request body read within its decode bounds is not read.
#[derive(Debug, Error)]
pub enum BoundedReadFailure {
    /// The body does not read as the type; the reader's failure, positioned
    /// in the text.
    #[error(transparent)]
    Unreadable(#[from] sonic_rs::Error),
    /// The body holds an entity over its value limit, found while it is read.
    #[error(transparent)]
    OverBudget(PayloadBudgetExceeded),
}
