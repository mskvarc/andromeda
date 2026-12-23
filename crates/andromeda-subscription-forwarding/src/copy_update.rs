//! Updating the reduced copy a context source holds (clause 5.8.1.4,
//! "updated"), and what follows from what the source made of the update.
//!
//! The source decides the filters its copy carries (clause 5.8.6), so a copy
//! that missed an update of the local subscription would notify by filters the
//! subscriber replaced. A copy whose source never takes the update is
//! withdrawn and placed again as the subscription stands. One whose source
//! gave no verdict owes the update, and the tenant's background pass sends it
//! again after [`UPDATE_RETRY`].
//!
//! An update carries the whole reduction, the notification endpoint included,
//! so a copy its source took names the receiver this broker serves and owes
//! nothing. What a copy that owes an update still holds is not known, so the
//! update it is sent next deletes every member the subscription lacks.

use crate::{error::SubscriptionForwardingError, redirect_ledger::RedirectTarget, reduced_copy::ReducedSubscription, service::SubscriptionForwardingService};
use andromeda_federation::{
    answer_verdict::AnswerVerdict,
    subscription::{ForwardedSubscription, SubscriptionForward, SubscriptionForwardAdmission, reads_member_deletions},
    subscription_forward_failure::SubscriptionForwardFailure,
};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription, subscription_request::SubscriptionRequest};
use andromeda_subscription::{deleted_members::DeletedMembers, forwarding_hook::ForwardedCopy};
use std::{borrow::Cow, time::Duration};
use tracing::{debug, warn};

/// How long after an update that got no verdict the companion or copy is
/// updated again.
pub(crate) const UPDATE_RETRY: Duration = Duration::from_secs(60);

/// What a source made of an update of the copy it holds.
#[derive(Debug)]
enum CopyUpdate {
    /// The source took the update, so the copy names the current receiver.
    Taken,
    /// The registration does not advertise the update of subscriptions, so
    /// nothing was sent.
    NotAdvertised,
    /// The update takes a filter from the copy and the source's version reads
    /// no deletion, so nothing was sent: the source would go on deciding by it.
    Unreadable,
    /// The source never takes the update as sent, because it refused it as
    /// sent or the registration loops back into this broker.
    Refused(SubscriptionForwardFailure),
    /// No verdict came back, or one that depends on the moment the update
    /// came, so the source may take it another time.
    Withheld(SubscriptionForwardFailure),
}

impl CopyUpdate {
    /// What `forwarded`, the forward of an update, says the source made of it.
    fn of(forwarded: &ForwardedSubscription) -> CopyUpdate {
        if forwarded.admission == SubscriptionForwardAdmission::NotAdvertised {
            return CopyUpdate::NotAdvertised;
        }
        let Some(failure) = forwarded.failure() else {
            return CopyUpdate::Taken;
        };
        let verdict = match &failure {
            SubscriptionForwardFailure::Answered(answer) => answer.verdict(),
            SubscriptionForwardFailure::Transport(_) => AnswerVerdict::Withheld,
            SubscriptionForwardFailure::LoopDetected => AnswerVerdict::Refused,
            SubscriptionForwardFailure::NotAdvertised => return CopyUpdate::NotAdvertised,
        };
        match verdict {
            AnswerVerdict::Refused => CopyUpdate::Refused(failure),
            AnswerVerdict::Withheld => CopyUpdate::Withheld(failure),
        }
    }
}

/// Whether `fragment` deletes a filter the source decides by.
const fn deletes_filter(fragment: &SubscriptionRequest) -> bool {
    fragment.q.is_ngsi_ld_null() || fragment.geo_q.is_ngsi_ld_null() || fragment.scope_q.is_ngsi_ld_null() || fragment.json_keys.is_ngsi_ld_null()
}

impl SubscriptionForwardingService {
    /// Bring `copy` of `subscription` at `registration`'s source to the
    /// subscription as it stands, `deleted` naming the members the update took
    /// from it.
    ///
    /// # Errors
    ///
    /// Propagates the failure to process the subscription's `@context`, to
    /// reduce the subscription and to read or write the redirect ledger, the
    /// mappings and the routes.
    pub(crate) async fn follow_copy(
        &self,
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        copy: &ForwardedCopy,
        deleted: &DeletedMembers,
    ) -> Result<(), SubscriptionForwardingError> {
        match self.update_copy(subscription, registration, copy, deleted).await? {
            CopyUpdate::Taken => Ok(()),
            CopyUpdate::NotAdvertised => {
                debug!(subscription = %subscription.id, registration = %registration.id, "registration does not advertise updateSubscription; the copy is placed again");
                self.place_again(subscription, registration, copy).await
            }
            CopyUpdate::Unreadable => {
                debug!(subscription = %subscription.id, registration = %registration.id, "the version of the source reads no deletion of a filter; the copy is placed again");
                self.place_again(subscription, registration, copy).await
            }
            CopyUpdate::Refused(failure) => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "the source refused the update of its reduced subscription copy; the copy is placed again");
                self.place_again(subscription, registration, copy).await
            }
            CopyUpdate::Withheld(failure) => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "the update of a reduced subscription copy got no verdict from the source; it is sent again later");
                self.redirects.owe_update(&subscription.id, copy, UPDATE_RETRY).await
            }
        }
    }

    /// Send `registration`'s source the update of `copy` to `subscription` as
    /// it stands, each member in `deleted` as a deletion, and every member the
    /// subscription lacks when the copy owes an update already.
    ///
    /// A copy whose source took the update is recorded as owing nothing.
    async fn update_copy(
        &self,
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        copy: &ForwardedCopy,
        deleted: &DeletedMembers,
    ) -> Result<CopyUpdate, SubscriptionForwardingError> {
        let form = self.copy_form(subscription);
        let names = self.names_of(&form.context).await?;
        let deleted = if self.redirects.owes_update(&subscription.id, copy).await? {
            Cow::Owned(DeletedMembers::every())
        } else {
            Cow::Borrowed(deleted)
        };
        // Boxed: the fragment is held across the forward, and the request is a wide value.
        let fragment = Box::new(
            ReducedSubscription::reduce(subscription, registration, &self.receiver, &copy.remote_subscription, form.carriage, &names)
                .await?
                .as_fragment(&deleted, form.carriage),
        );
        if deletes_filter(&fragment) && !reads_member_deletions(registration)? {
            return Ok(CopyUpdate::Unreadable);
        }
        let forwarded = self
            .federation
            .forward_subscription(
                registration,
                SubscriptionForward::Update {
                    remote_id: &copy.remote_subscription,
                    body: &fragment,
                    context: &form.context,
                },
            )
            .await;
        let update = CopyUpdate::of(&forwarded);
        match update {
            CopyUpdate::Taken => {
                self.redirects
                    .redirected(&subscription.id, &RedirectTarget::Copy(copy.clone())) // clone: the ledger names a copy by an owned target
                    .await?;
            }
            CopyUpdate::NotAdvertised | CopyUpdate::Unreadable | CopyUpdate::Refused(_) | CopyUpdate::Withheld(_) => {}
        }
        Ok(update)
    }
}

#[cfg(test)]
mod tests {
    use crate::copy_update::CopyUpdate;
    use andromeda_federation::{
        answer_body::AnswerBody,
        outcome::ForwardedWriteOutcome,
        subscription::{ForwardedSubscription, SubscriptionForwardAdmission},
    };

    fn forwarded(outcome: ForwardedWriteOutcome) -> ForwardedSubscription {
        ForwardedSubscription {
            admission: SubscriptionForwardAdmission::Forwarded,
            outcome: Some(outcome),
        }
    }

    fn answered(status: u16) -> ForwardedSubscription {
        forwarded(ForwardedWriteOutcome::RemoteHttpFailure {
            status,
            body: AnswerBody::Absent,
        })
    }

    #[test]
    fn a_completed_update_is_taken() {
        let completed = forwarded(ForwardedWriteOutcome::Completed {
            status: 204,
            body: AnswerBody::Absent,
        });
        assert!(matches!(CopyUpdate::of(&completed), CopyUpdate::Taken));
    }

    #[test]
    fn an_update_never_sent_is_not_advertised() {
        let unsent = ForwardedSubscription {
            admission: SubscriptionForwardAdmission::NotAdvertised,
            outcome: None,
        };
        assert!(matches!(CopyUpdate::of(&unsent), CopyUpdate::NotAdvertised));
    }

    /// A 404 says the source holds no copy under the identifier, and a 400
    /// refuses the fragment as sent, so neither is taken another time.
    #[test]
    fn an_update_the_source_refused_as_sent_is_refused() {
        for status in [400, 404] {
            assert!(matches!(CopyUpdate::of(&answered(status)), CopyUpdate::Refused(_)), "{status}");
        }
        assert!(matches!(
            CopyUpdate::of(&forwarded(ForwardedWriteOutcome::LoopDetected)),
            CopyUpdate::Refused(_)
        ));
    }

    #[test]
    fn an_update_answered_by_the_moment_it_came_is_withheld() {
        for status in [429, 500, 503, 504] {
            assert!(matches!(CopyUpdate::of(&answered(status)), CopyUpdate::Withheld(_)), "{status}");
        }
    }
}
