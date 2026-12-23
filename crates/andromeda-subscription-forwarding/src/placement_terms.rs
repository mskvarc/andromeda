//! What every companion and copy of a tenant is placed under that its
//! subscription does not state (clause 5.8.1.4).
//!
//! Both are settings of the deployment, so they can change between two runs of
//! the broker while the copies placed under them stay at their sources.

use crate::{receiver::ReceiverEndpoint, reduced_copy::FilterCarriage};

/// The deployment settings the companions and copies are placed under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementTerms {
    /// The receiver every companion and copy notifies.
    pub receiver: ReceiverEndpoint,
    /// How the copies of a subscription that leaves `splitEntities` out carry
    /// its filters, as the deployment's default of that member prescribes.
    pub default_carriage: FilterCarriage,
}
