//! The background pass of a tenant over what its subscriptions still owe their
//! context sources.
//!
//! A step that brings a subscription's copies up to date can end early: a source
//! does not answer, a read fails, the tenant is unloaded or the process stops.
//! What it leaves is a companion or copy owed an update, a claim no answer
//! settled, or a copy owed its deletion, each with the instant it falls due. The
//! deployment's settings owe updates as well: clause 5.8.1.4 sets the
//! notification endpoint of a copy "to that of the local Broker", and one placed
//! under another receiver has every notification it sends refused, while the
//! default of `splitEntities` decides whether the copy of a subscription that
//! leaves the member out carries its filters. The tenant adopts the settings it
//! runs under before it serves a request, which makes what was placed under
//! others owe an update.
//!
//! A pass goes on while anything is due, for [`PASS_TIME`] at most. The
//! companions go first, for a share of it, since bringing one up to date reaches
//! no source: a copy a companion calls for is claimed, and is due with the
//! others. The sources are then visited in rounds
//! ([`source_round`](crate::source_round)), what one source is owed being sent
//! one after the other for [`SOURCE_TIME`] in each.
//!
//! The copies placed under earlier terms come last. A change of the terms puts
//! every copy of the tenant behind at once, and what a client changed since is
//! sent before them: a page of them is owed its update once nothing else is due,
//! and is sent before the next one is. They go to [`BACKLOG_SOURCES_AT_ONCE`]
//! sources at once, so the requests of clients keep most of the tenant's
//! connections while a long backlog is worked off. The comparison of the companions
//! with the registrations written
//! ([`companion_comparison`](crate::companion_comparison)) takes turns with them,
//! a page of [`OVERDUE_PAGE`] each time.

use crate::{
    companion_comparison::ComparisonPage,
    copy_sender::CopySender,
    distribution_step::Distribution,
    error::SubscriptionForwardingError,
    redirect_ledger::RedirectTarget,
    service::SubscriptionForwardingService,
    source_round::{SourceWalk, VisitEnd, WithholdingSources},
    source_verdict::SourceVerdict,
    source_worklist::DueWork,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::FutureExt;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tracing::warn;

/// How much is read at once of what a tenant's companions, or one source, are
/// owed.
const OVERDUE_PAGE: u32 = 100;

/// How long a pass goes on starting visits. With the last request of each it
/// ends before the next pass is due.
const PASS_TIME: Duration = Duration::from_secs(45);

/// How long a pass goes on bringing companions up to date.
const COMPANION_TIME: Duration = Duration::from_secs(15);

/// The companions one pass brings up to date at most. Each is notified of the
/// registrations it matches, which reads them all, so a registration that
/// changes meanwhile waits for these.
const COMPANIONS_A_PASS: u32 = 1_000;

/// How long one source is sent what it is owed in one round before its rest is
/// left to the next. It is taken before each request and not during one.
const SOURCE_TIME: Duration = Duration::from_secs(5);

/// How many copies placed under earlier terms are owed their update at once.
/// What a client changes meanwhile waits for these at most.
const BACKLOG_PAGE: u32 = 400;

/// How many sources are sent the copies placed under earlier terms beside each
/// other.
const BACKLOG_SOURCES_AT_ONCE: usize = 4;

/// The lease of a copy claimed in a pass: it is due at once, since the same pass
/// sends what is due after it has claimed.
const DUE_AT_ONCE: Duration = Duration::ZERO;

/// What a pass compared of the companions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compared {
    /// A page of them.
    APage,
    /// None, since no walk is under way or due.
    Nothing,
}

impl SubscriptionForwardingService {
    /// Bring up to date every companion and copy that has fallen due, delete
    /// every withdrawn copy whose deletion has, compare the companions with the
    /// registrations written, and bring the copies placed under earlier terms to the
    /// adopted ones, as far as the time of a pass allows.
    ///
    /// One that fails is logged and made due again as
    /// [`UPDATE_RETRY`](crate::update_retry::UPDATE_RETRY) spaces the attempts,
    /// and the pass goes on with the others.
    ///
    /// # Errors
    ///
    /// Propagates the ledgers' failure to read what is due.
    pub async fn settle_overdue(self: &Arc<Self>) -> Result<(), SubscriptionForwardingError> {
        let began = Instant::now();
        self.settle_companions(began + COMPANION_TIME).await?;
        let until = began + PASS_TIME;
        let withholding = WithholdingSources::default();
        let walk = |at_once| SourceWalk {
            position: &self.walk_position,
            withholding: &withholding,
            at_once,
            until,
        };
        let at_once = self.federation.forwarding_concurrency().get();
        self.visit_sources(&walk(at_once)).await?;
        while Instant::now() < until {
            let compared = self.compare_companions().await?;
            let owed = self.redirects.owe_adopted_terms(BACKLOG_PAGE).await?;
            if compared == Compared::Nothing && owed == 0 {
                return Ok(());
            }
            self.visit_sources(&walk(at_once.min(BACKLOG_SOURCES_AT_ONCE))).await?;
        }
        Ok(())
    }

    /// Compare a page of companions with the registrations written since the last
    /// walk over them began, claiming each copy that is missing. The walk ends where
    /// no such registration is left: one written from now on asks for the next.
    ///
    /// One that can't be compared is owed what a companion just linked is, so the
    /// walk goes on and the companion is compared with every registration later.
    async fn compare_companions(&self) -> Result<Compared, SubscriptionForwardingError> {
        let Some(page) = self.comparisons.next_page(OVERDUE_PAGE).await? else {
            return Ok(Compared::Nothing);
        };
        if self.written_since(page.start.since).await?.is_empty() {
            self.comparisons.compared(&ComparisonPage { end: None, ..page }).await?;
            return Ok(Compared::APage);
        }
        for local in &page.companions {
            if let Err(error) = self.compare_companion(local, page.start.since, DUE_AT_ONCE).boxed().await {
                warn!(subscription = %local, %error, "a companion could not be compared with the registrations written; it is compared later");
                let state = self.mappings.companion_of(local).await?;
                if let Some(companion) = state.and_then(|state| state.id) {
                    self.mappings.link_companion(local, &companion).await?;
                }
            }
        }
        self.comparisons.compared(&page).await?;
        Ok(Compared::APage)
    }

    /// Bring up to date the companions that have fallen due and then those linked
    /// before the adopted receiver, until none is left, [`COMPANIONS_A_PASS`]
    /// were or `until` is reached.
    ///
    /// The copies a companion withdraws are owed their deletion, which falls due
    /// for a later pass.
    async fn settle_companions(&self, until: Instant) -> Result<(), SubscriptionForwardingError> {
        let mut taken = 0;
        while taken < COMPANIONS_A_PASS {
            let companions = self.redirects.overdue_companions(OVERDUE_PAGE).await?;
            for local in &companions {
                if Instant::now() >= until {
                    return Ok(());
                }
                if let Err(error) = self.distribute(local, DUE_AT_ONCE).boxed().await {
                    self.postpone_owed(local, &RedirectTarget::Companion, &error).await;
                }
                taken += 1;
            }
            if companions.is_empty() && self.redirects.owe_adopted_receiver(OVERDUE_PAGE).await? == 0 {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Visit the sources something is due at, as `walk` says.
    async fn visit_sources(self: &Arc<Self>, walk: &SourceWalk<'_>) -> Result<(), SubscriptionForwardingError> {
        walk.run(
            |after| async move { self.worklist.next_source(after.as_ref()).await }.boxed(),
            |registration| async move { self.visit(&registration, walk.until).await }.boxed(),
        )
        .await
    }

    /// Send the source of `registration` what has fallen due there, for
    /// [`SOURCE_TIME`]. The background pass sends it the rest.
    ///
    /// # Errors
    ///
    /// Propagates the ledgers' failure to read what is due.
    pub(crate) async fn visit_registration(self: &Arc<Self>, registration: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.visit(registration, Instant::now() + SOURCE_TIME).await.map(drop)
    }

    /// Send the source of `registration` what it is owed, one after the other,
    /// for [`SOURCE_TIME`] and not beyond `until`.
    async fn visit(self: &Arc<Self>, registration: &Identifier, until: Instant) -> Result<VisitEnd, SubscriptionForwardingError> {
        let until = until.min(Instant::now() + SOURCE_TIME);
        loop {
            let due = self.worklist.due_at(registration, OVERDUE_PAGE).await?;
            let is_last_page = due.len() < OVERDUE_PAGE as usize;
            for one in due {
                if Instant::now() >= until {
                    return Ok(VisitEnd::OutOfTime);
                }
                match self.settle(registration, one).await {
                    SourceVerdict::Ruled => {}
                    SourceVerdict::Withheld => return Ok(VisitEnd::Withheld),
                }
            }
            if is_last_page {
                return Ok(VisitEnd::Finished);
            }
        }
    }

    /// Settle `work`, which is due at the source of `registration`, or make it
    /// due again later. One that failed counts as withheld, since what kept it
    /// from being settled may keep the rest.
    async fn settle(self: &Arc<Self>, registration: &Identifier, work: DueWork) -> SourceVerdict {
        match work {
            DueWork::Copy(local) => match self.settle_owed_copy(&local, registration).await {
                Ok(verdict) => verdict,
                Err(error) => {
                    let copy = RedirectTarget::CopyAt(registration.clone()); // clone: the ledger names a copy by an owned target
                    self.postpone_owed(&local, &copy, &error).await;
                    SourceVerdict::Withheld
                }
            },
            DueWork::Deletion(remote) => {
                let copy = ForwardedCopy {
                    registration: registration.clone(), // clone: a copy owns the registration it names
                    remote_subscription: remote,
                };
                self.settle_withdrawal(&copy).await
            }
        }
    }

    /// Bring the copy of `local` at `registration` up to date by the rule its
    /// companion gives, the companion being brought up to date first when it is
    /// behind. Where that withdraws the copies of `local`, the one at
    /// `registration` is deleted at once.
    async fn settle_owed_copy(self: &Arc<Self>, local: &Identifier, registration: &Identifier) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let rule = match self.standing_rule(local).await? {
            Some(rule) => rule,
            None => match self.distribute(local, DUE_AT_ONCE).boxed().await? {
                Distribution::Mirrored { rule, .. } => rule,
                Distribution::Withdrawn(copies) => {
                    let mut verdict = SourceVerdict::Ruled;
                    for copy in copies.iter().filter(|copy| copy.registration == *registration) {
                        verdict = verdict.and(self.settle_withdrawal(copy).await);
                    }
                    return Ok(verdict);
                }
                Distribution::Gone => return Ok(SourceVerdict::Ruled),
            },
        };
        self.bring_copy(local, registration, &rule, CopySender::BackgroundPass).boxed().await
    }

    /// Delete the withdrawn `copy` at its source, or make its deletion due again
    /// later. One a run still asks another source about is only put off, since that
    /// source may be the one that holds it.
    async fn settle_withdrawal(&self, copy: &ForwardedCopy) -> SourceVerdict {
        let settled = if self.left_copies.is_held(&copy.remote_subscription) {
            self.withdrawals
                .defer_withdrawal(&copy.remote_subscription)
                .await
                .map(|()| SourceVerdict::Ruled)
        } else {
            self.delete_owed(copy, CopySender::BackgroundPass).await
        };
        match settled {
            Ok(verdict) => verdict,
            Err(error) => {
                warn!(registration = %copy.registration, remote = %copy.remote_subscription, %error, "a withdrawn subscription copy could not be deleted");
                if let Err(error) = self.withdrawals.postpone_withdrawal(&copy.remote_subscription).await {
                    warn!(registration = %copy.registration, remote = %copy.remote_subscription, %error, "an owed deletion could not be postponed");
                }
                SourceVerdict::Withheld
            }
        }
    }

    /// Make `target` of `local` due again later, after `error` kept it from being
    /// brought up to date.
    async fn postpone_owed(&self, local: &Identifier, target: &RedirectTarget, error: &SubscriptionForwardingError) {
        warn!(subscription = %local, ?target, %error, "a companion or copy owed an update could not be brought up to date");
        if let Err(error) = self.redirects.postpone(local, target).await {
            warn!(subscription = %local, ?target, %error, "an owed update could not be postponed");
        }
    }
}
