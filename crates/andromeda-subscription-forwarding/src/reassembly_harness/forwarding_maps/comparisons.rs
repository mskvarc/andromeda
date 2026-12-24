//! The mappings of a re-assembly test as the ledger of the comparison.

use crate::{
    companion_comparison::{CompanionComparison, ComparisonPage, ComparisonStart},
    error::SubscriptionForwardingError,
    reassembly_harness::forwarding_maps::ForwardingMaps,
    update_retry::UPDATE_RETRY,
};
use async_trait::async_trait;
use chrono::Utc;

/// The key the one local subscription has.
const LOCAL_KEY: i64 = 1;

#[async_trait]
impl CompanionComparison for ForwardingMaps {
    async fn next_page(&self, _limit: u32) -> Result<Option<ComparisonPage>, SubscriptionForwardingError> {
        let mut rows = self.rows();
        if rows.walk.is_none() {
            rows.walk = rows
                .changed_since
                .take_if(|since| *since + UPDATE_RETRY.first() <= Utc::now())
                .map(|since| ComparisonStart { since, after: 0 });
        }
        let walk = rows.walk;
        let has_companion = rows.companion.is_some();
        drop(rows);
        Ok(walk.map(|start| {
            let is_ahead = has_companion && start.after < LOCAL_KEY;
            ComparisonPage {
                start,
                end: is_ahead.then_some(LOCAL_KEY),
                companions: if is_ahead { vec![self.local.clone()] } else { Vec::new() },
            }
        }))
    }

    async fn compared(&self, page: &ComparisonPage) -> Result<(), SubscriptionForwardingError> {
        let mut rows = self.rows();
        if rows.walk == Some(page.start) {
            rows.walk = page.end.map(|after| ComparisonStart { after, ..page.start });
        }
        drop(rows);
        Ok(())
    }
}
